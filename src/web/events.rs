//! `/api/v1/events` (design/live.md): which feature's build changed, never what it changed to.
//!
//! One read-only stream of server-sent events. A page refetches the JSON it reads anyway, under that feature's own
//! rules.
//!
//! - A watcher thread compares each feature's state file and `current` link once a second, and broadcasts a line for
//!   each that changed.
//! - Each stream starts with `retry` and a `hello` holding every feature's line, then sends a `build` event per change
//!   and a comment every 25 seconds.
//! - Bounded: at most [`STREAMS`] at once, [`BUFFER`] events behind before a stream is closed, a write that waits
//!   longer than [`WRITE`] closes it, and no stream lives past [`LIFETIME`]. A stop signal closes every one at once.

use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::thread;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::{Frame, SizeHint};
use serde::Serialize;
use tokio::sync::{Semaphore, broadcast, mpsc, watch};

use crate::status;

/// The most streams open at once; the next is answered 503, and its page polls.
pub const STREAMS: usize = 32;
/// How many events a stream may fall behind before it is closed (and the browser reconnects to a `hello`).
pub const BUFFER: usize = 64;
/// How long one write may wait on a client that does not read.
pub const WRITE: Duration = Duration::from_secs(10);
/// How often an idle stream gets a comment, so no proxy or phone network drops it.
pub const HEARTBEAT: Duration = Duration::from_secs(25);
/// How long a stream lives before the server closes it and the browser reconnects.
pub const LIFETIME: Duration = Duration::from_secs(3600);
/// How often the watcher looks at the state files.
const POLL: Duration = Duration::from_secs(1);
/// What the browser waits before it reconnects, in milliseconds.
const RETRY_MS: u32 = 5000;

/// What an event says about one feature: what `/api/v1/portal.json` already shows, less the count and reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    /// The feature.
    pub feature: String,
    /// `ok`, `fail`, `unknown` or `not-built`.
    pub state: &'static str,
    /// When the last good build finished.
    pub built_at: Option<String>,
    /// When the last build was tried.
    pub attempted_at: Option<String>,
}

/// Every feature's line, in the order given.
pub fn lines(state: &Path, names: &[String]) -> Vec<Line> {
    names
        .iter()
        .map(|name| {
            let build = status::build_of(state, name);
            Line {
                feature: build.name,
                state: build.state,
                built_at: build.built_at,
                attempted_at: build.attempted_at,
            }
        })
        .collect()
}

/// What changes when a build publishes or fails: the state file's text and where `current` points.
fn signature(state: &Path, name: &str) -> (Option<String>, Option<PathBuf>) {
    (
        fs::read_to_string(state.join("build").join(format!("{name}.state"))).ok(),
        fs::read_link(state.join("www").join(name).join("current")).ok(),
    )
}

/// The events of one site: the broadcast, the stream slots and the stop.
#[derive(Debug)]
pub struct Hub {
    state: PathBuf,
    names: Vec<String>,
    sender: broadcast::Sender<Line>,
    slots: Arc<Semaphore>,
    stop: watch::Sender<bool>,
    sequence: Arc<AtomicU64>,
}

impl Hub {
    /// The hub for these features' state.
    pub fn new(state: &Path, names: Vec<String>) -> Self {
        Self {
            state: state.to_path_buf(),
            names,
            sender: broadcast::channel(BUFFER).0,
            slots: Arc::new(Semaphore::new(STREAMS)),
            stop: watch::channel(false).0,
            sequence: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Starts the watcher thread. It ends at [`Hub::close`].
    pub fn watch(&self) {
        let state = self.state.clone();
        let names = self.names.clone();
        let sender = self.sender.clone();
        let stop = self.stop.subscribe();
        // Taken here, before the thread runs: a build that publishes after `watch` returns is always a change.
        let mut seen: Vec<_> = names.iter().map(|name| signature(&state, name)).collect();
        thread::spawn(move || {
            while !*stop.borrow() {
                thread::sleep(POLL);
                for (name, before) in names.iter().zip(seen.iter_mut()) {
                    let now = signature(&state, name);
                    if now != *before {
                        *before = now;
                        if let Some(line) = lines(&state, std::slice::from_ref(name)).pop() {
                            // No receiver is no stream open: nothing to do.
                            let _ignored = sender.send(line);
                        }
                    }
                }
            }
        });
    }

    /// Tells the watcher and every stream to end.
    pub fn close(&self) {
        self.stop.send_replace(true);
    }

    /// Sends a line to every open stream, as the watcher does.
    #[cfg(test)]
    pub fn send(&self, line: Line) {
        let _ignored = self.sender.send(line);
    }

    /// Opens a stream, or `None` when [`STREAMS`] are open already. Must be called within the runtime.
    pub fn open(&self) -> Option<Body> {
        let permit = Arc::clone(&self.slots).try_acquire_owned().ok()?;
        let mut events = self.sender.subscribe();
        let mut stop = self.stop.subscribe();
        let sequence = Arc::clone(&self.sequence);
        let hello = format!(
            "retry: {RETRY_MS}\n\n{}",
            event(
                "hello",
                &sequence,
                &Hello {
                    features: lines(&self.state, &self.names)
                }
            )
        );
        let (out, body) = mpsc::channel::<Bytes>(4);
        tokio::spawn(async move {
            let _permit = permit;
            if *stop.borrow_and_update() || out.send_timeout(Bytes::from(hello), WRITE).await.is_err() {
                return;
            }
            let end = tokio::time::sleep(LIFETIME);
            tokio::pin!(end);
            let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
            loop {
                let chunk = tokio::select! {
                    () = &mut end => break,
                    _ = stop.changed() => break,
                    _ = beat.tick() => Bytes::from_static(b": keep-alive\n\n"),
                    got = events.recv() => match got {
                        Ok(line) => Bytes::from(event("build", &sequence, &line)),
                        // Lagged or closed: the browser reconnects and starts again from a hello.
                        Err(_) => break,
                    },
                };
                if out.send_timeout(chunk, WRITE).await.is_err() {
                    break;
                }
            }
        });
        Some(Body::Stream(body))
    }
}

#[derive(Serialize)]
struct Hello {
    features: Vec<Line>,
}

/// One event: its name, an id that only ever grows, and its data on one line.
fn event(name: &str, sequence: &AtomicU64, data: &impl Serialize) -> String {
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let id = sequence.fetch_add(1, Ordering::Relaxed);
    let json = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_owned());
    format!("event: {name}\nid: {at}-{id}\ndata: {json}\n\n")
}

/// A response body: whole, or a stream of events.
#[derive(Debug)]
pub enum Body {
    /// Every other response.
    Full(Full<Bytes>),
    /// An event stream: it ends when its sender does.
    Stream(mpsc::Receiver<Bytes>),
}

impl hyper::body::Body for Body {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match self.get_mut() {
            Self::Full(full) => Pin::new(full).poll_frame(cx),
            Self::Stream(stream) => stream
                .poll_recv(cx)
                .map(|chunk| chunk.map(|bytes| Ok(Frame::data(bytes)))),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Full(full) => full.is_end_stream(),
            Self::Stream(_) => false,
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Full(full) => full.size_hint(),
            Self::Stream(_) => SizeHint::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use http_body_util::BodyExt as _;

    use super::*;

    fn line(feature: &str, state: &'static str) -> Line {
        Line {
            feature: feature.to_owned(),
            state,
            built_at: None,
            attempted_at: None,
        }
    }

    async fn next(body: &mut Body) -> String {
        let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
            .await
            .expect("a frame in time")
            .expect("not the end")
            .expect("no error");
        String::from_utf8(frame.into_data().expect("data").to_vec()).expect("UTF-8")
    }

    #[tokio::test]
    async fn a_stream_says_hello_then_each_build() {
        let dir = tempfile::tempdir().expect("a directory");
        fs::create_dir_all(dir.path().join("build")).expect("a directory");
        fs::write(
            dir.path().join("build/alpha.state"),
            "state=ok\nbuilt_at=2026-12-19T00:00:00Z\ncount=3\nreason=/secret\n",
        )
        .expect("written");
        let hub = Hub::new(dir.path(), vec!["alpha".to_owned(), "beta".to_owned()]);
        let mut body = hub.open().expect("a stream");
        let hello = next(&mut body).await;
        assert!(hello.starts_with("retry: 5000\n\nevent: hello\nid: "), "{hello}");
        assert!(
            hello.contains(r#""feature":"alpha","state":"ok","built_at":"2026-12-19T00:00:00Z""#),
            "{hello}"
        );
        assert!(hello.contains(r#""feature":"beta","state":"not-built""#), "{hello}");
        assert!(
            !hello.contains("count") && !hello.contains("secret"),
            "no count, no reason: {hello}"
        );
        hub.send(line("beta", "fail"));
        let build = next(&mut body).await;
        assert!(build.starts_with("event: build\nid: "), "{build}");
        assert!(
            build.ends_with(
                "data: {\"feature\":\"beta\",\"state\":\"fail\",\"built_at\":null,\"attempted_at\":null}\n\n"
            ),
            "{build}"
        );
        hub.close();
        let end = tokio::time::timeout(Duration::from_secs(5), body.frame())
            .await
            .expect("ends in time");
        assert!(end.is_none(), "a stop ends the stream");
    }

    #[tokio::test]
    async fn streams_are_bounded() {
        let dir = tempfile::tempdir().expect("a directory");
        let hub = Hub::new(dir.path(), Vec::new());
        let open: Vec<Body> = (0..STREAMS).map(|_| hub.open().expect("a stream")).collect();
        assert!(hub.open().is_none(), "one more than STREAMS is refused");
        drop(open);
        // A slot comes back once its stream's task sees the body gone, at its next write.
        hub.close();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            hub.slots.available_permits() == STREAMS,
            "every slot is back after a stop"
        );
    }

    #[tokio::test]
    async fn a_stream_that_falls_behind_is_closed() {
        let dir = tempfile::tempdir().expect("a directory");
        let hub = Hub::new(dir.path(), Vec::new());
        let mut body = hub.open().expect("a stream");
        let _hello = next(&mut body).await;
        for n in 0..(BUFFER + 10) {
            hub.send(line(&format!("f{n}"), "ok"));
        }
        let mut frames = 0;
        while let Ok(Some(_frame)) = tokio::time::timeout(Duration::from_secs(5), body.frame()).await {
            frames += 1;
            assert!(frames <= BUFFER + 10, "the stream ends");
        }
        assert!(
            frames < BUFFER + 10,
            "lagging closes the stream instead of sending everything"
        );
    }

    #[tokio::test]
    async fn the_watcher_sees_a_publish() {
        let dir = tempfile::tempdir().expect("a directory");
        let hub = Hub::new(dir.path(), vec!["alpha".to_owned()]);
        hub.watch();
        let mut body = hub.open().expect("a stream");
        let _hello = next(&mut body).await;
        fs::create_dir_all(dir.path().join("build")).expect("a directory");
        fs::write(dir.path().join("build/alpha.state"), "state=ok\n").expect("written");
        let build = next(&mut body).await;
        assert!(build.contains(r#""feature":"alpha","state":"ok""#), "{build}");
        hub.close();
    }
}
