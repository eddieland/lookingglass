//! The portal's HTTP server, which replaced Caddy: design/http.md.
//!
//! `lookingglass http` serves the portal on the unix socket or `127.0.0.1:PORT`, behind `tailscale serve`, started
//! and reaped by the supervisor. Every request goes through
//! the same layers, in this order:
//!
//! 1. the access log line, written when the response is done;
//! 2. the common headers, on every response;
//! 3. the request's form: an origin-form target (400);
//! 4. auth (403): nothing is served before it;
//! 5. the method gate: GET and HEAD (405);
//! 6. the path check (404);
//! 7. the router: `/api/v1`, the features' root files, the features' routes, the portal, else 404.
//!
//! The request's form is checked before auth because it is the parser's business: a 400 says nothing about who may
//! come in, and an `OPTIONS *` must never get an answer from outside the auth layer, as it does from Go's server.

pub mod api;
pub mod auth;
pub mod events;
pub mod files;
pub mod path;

use std::convert::Infallible;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::Semaphore;

use self::auth::{Auth, Login, TailscaleHeader};
use self::files::{Lookup, Reply};
use crate::config::Config;
use crate::feature::{Feature, Slash};

/// The policy for portal pages, and the default for a feature without its own.
pub const PORTAL_CSP: &str = "default-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
/// The 403 page renders without a second request (a denied visitor gets 403 for a stylesheet too), so its styles
/// are inline and its policy allows exactly that.
pub const DENIED_CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// How long a client has to send a request's headers.
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// The most bytes of headers a request may have; beyond is 431.
const HEADER_BYTES: usize = 16 * 1024;
/// The most header fields a request may have; beyond is 431.
const HEADER_FIELDS: usize = 100;
/// The most connections served at once; more wait in the accept queue.
const CONNECTIONS: usize = 256;
/// How long open connections get to finish after a stop signal.
const GRACE: Duration = Duration::from_secs(3);

/// A feature as the router mounts it.
#[derive(Debug, Clone)]
struct Mount {
    name: String,
    route: String,
    csp: String,
    frame_same_origin: bool,
    slash: Slash,
    root_files: Vec<String>,
}

/// What the server serves, fixed at start.
pub struct Site {
    state: PathBuf,
    transport: &'static str,
    mounts: Vec<Mount>,
    auth: Box<dyn Auth>,
    events: events::Hub,
}

impl std::fmt::Debug for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Site")
            .field("state", &self.state)
            .field("mounts", &self.mounts)
            .finish_non_exhaustive()
    }
}

/// The headers a response gets from the layer that made it, beyond the common ones.
#[derive(Debug, Clone, Copy)]
struct Policy<'a> {
    csp: &'a str,
    frame_same_origin: bool,
    error: bool,
    /// The event stream: `no-store`, and a body the connection fills (design/live.md).
    stream: bool,
}

impl<'a> Policy<'a> {
    const fn page(csp: &'a str) -> Self {
        Self {
            csp,
            frame_same_origin: false,
            error: false,
            stream: false,
        }
    }
}

const ERROR: Policy<'static> = Policy {
    csp: PORTAL_CSP,
    frame_same_origin: false,
    error: true,
    stream: false,
};

impl Site {
    /// The site for this config and these features (the ones that are on).
    pub fn new(config: &Config, features: &[Feature]) -> Self {
        Self::with_auth(
            config.state(),
            crate::status::listen_mode(config),
            features,
            Box::new(TailscaleHeader::new(config.allowed_logins())),
        )
    }

    /// The site with another auth check. `transport` is what `/api/v1/portal.json` reports.
    pub fn with_auth(state: &Path, transport: &'static str, features: &[Feature], auth: Box<dyn Auth>) -> Self {
        let mounts = features
            .iter()
            .filter(|f| f.enabled)
            .map(|f| {
                let csp = if f.csp.is_empty() {
                    PORTAL_CSP.to_owned()
                } else {
                    f.csp.clone()
                };
                Mount {
                    name: f.name.clone(),
                    route: f.route.clone(),
                    frame_same_origin: csp.contains("frame-ancestors 'self'"),
                    csp,
                    slash: f.slash,
                    root_files: f.root_files.clone(),
                }
            })
            .collect();
        let names = features.iter().filter(|f| f.enabled).map(|f| f.name.clone()).collect();
        Self {
            state: state.to_path_buf(),
            transport,
            mounts,
            auth,
            events: events::Hub::new(state, names),
        }
    }

    /// Every path the router answers with something other than 404, a route's own subpaths aside: what the
    /// router-walking test holds to the auth layer and the method gate.
    pub fn routes(&self) -> Vec<String> {
        let mut routes = vec![
            "/".to_owned(),
            "/assets/".to_owned(),
            "/api/v1/portal.json".to_owned(),
            "/api/v1/events".to_owned(),
        ];
        for mount in &self.mounts {
            routes.push(format!("/api/v1/{}.json", mount.name));
            routes.push(mount.route.clone());
            routes.push(format!("{}/", mount.route));
            routes.extend(mount.root_files.iter().map(|file| format!("/{file}")));
        }
        routes
    }

    /// Answers one request: every layer but the log. Blocking: it reads files.
    pub fn respond(&self, request: &Request<()>) -> (Response<Full<Bytes>>, String) {
        let login = auth::logged(request.headers());
        let (reply, policy) = self.layers(request);
        (finish(reply, policy), login)
    }

    fn layers(&self, request: &Request<()>) -> (Reply, Policy<'_>) {
        let uri = request.uri();
        let headers = request.headers();
        if uri.scheme().is_some() || uri.authority().is_some() || !uri.path().starts_with('/') {
            return (plain(StatusCode::BAD_REQUEST), ERROR);
        }
        let Some(login) = self.auth.check(headers) else {
            return self.error(StatusCode::FORBIDDEN);
        };
        if request.method() != Method::GET && request.method() != Method::HEAD {
            let mut reply = plain(StatusCode::METHOD_NOT_ALLOWED);
            reply
                .headers
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return (reply, ERROR);
        }
        let Some(path) = path::check(uri.path()) else {
            return self.error(StatusCode::NOT_FOUND);
        };
        self.route(&login, request, &path)
    }

    /// The router. Taking a [`Login`] is what keeps every route behind the auth layer.
    fn route(&self, _login: &Login, request: &Request<()>, path: &str) -> (Reply, Policy<'_>) {
        // First, so that no feature's route can shadow it.
        if let Some(name) = path.strip_prefix("/api/v1/") {
            return self.api(request, name);
        }
        for mount in &self.mounts {
            for file in &mount.root_files {
                if path.strip_prefix('/') == Some(file.as_str()) {
                    return self.root_file(mount, request, file);
                }
            }
        }
        for mount in &self.mounts {
            let under = if path == mount.route {
                match mount.slash {
                    Slash::Redirect => {
                        let mut reply = Reply::empty(StatusCode::PERMANENT_REDIRECT);
                        set_location(&mut reply, &format!("{}/", mount.route));
                        return (reply, policy_of(mount));
                    }
                    Slash::Both => "/",
                }
            } else if let Some(rest) = path.strip_prefix(mount.route.as_str()).filter(|r| r.starts_with('/')) {
                rest
            } else {
                continue;
            };
            return self.feature(mount, request, under);
        }
        if path == "/" {
            return self.portal(request, "index.html");
        }
        if let Some(asset) = path.strip_prefix("/assets/").filter(|a| !a.is_empty()) {
            return self.portal(request, &format!("assets/{asset}"));
        }
        self.error(StatusCode::NOT_FOUND)
    }

    /// `/api/v1/portal.json`, `/api/v1/events`, or a feature's own `<name>.json`.
    fn api(&self, request: &Request<()>, file: &str) -> (Reply, Policy<'_>) {
        if file == "events" {
            // The headers only: `handle` gives a GET its stream.
            let mut reply = Reply::empty(StatusCode::OK);
            reply
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
            let policy = Policy {
                stream: true,
                ..Policy::page(PORTAL_CSP)
            };
            return (reply, policy);
        }
        if file == "portal.json" {
            let names: Vec<String> = self.mounts.iter().map(|m| m.name.clone()).collect();
            let portal = api::portal(
                &self.state,
                self.transport,
                &names,
                &crate::version::BuildInfo::current(),
            );
            let mut reply = Reply::empty(StatusCode::OK);
            reply
                .headers
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            reply.body = Bytes::from(serde_json::to_vec(&portal).unwrap_or_default());
            return (reply, Policy::page(PORTAL_CSP));
        }
        let own = file
            .strip_suffix(".json")
            .and_then(|name| self.mounts.iter().find(|m| m.name == name));
        own.map_or_else(
            || self.error(StatusCode::NOT_FOUND),
            |mount| self.root_file(mount, request, file),
        )
    }

    /// The real path of a feature's current build, or `None` when it has none (503).
    fn build_of(&self, mount: &Mount) -> Option<PathBuf> {
        let current = self.state.join("www").join(&mount.name).join("current");
        fs::canonicalize(current).ok().filter(|real| real.is_dir())
    }

    fn root_file(&self, mount: &Mount, request: &Request<()>, file: &str) -> (Reply, Policy<'_>) {
        let Some(build) = self.build_of(mount) else {
            return self.error(StatusCode::SERVICE_UNAVAILABLE);
        };
        match files::lookup(&build, file) {
            Lookup::File(found) => (
                files::serve(request.method(), request.headers(), *found),
                Policy::page(PORTAL_CSP),
            ),
            Lookup::Dir | Lookup::Missing => self.error(StatusCode::NOT_FOUND),
        }
    }

    /// A feature's route, with Quartz's pretty URLs: `/r/x` is `x`, else `x.html`.
    fn feature<'a>(&'a self, mount: &'a Mount, request: &Request<()>, under: &str) -> (Reply, Policy<'a>) {
        let Some(build) = self.build_of(mount) else {
            return self.error(StatusCode::SERVICE_UNAVAILABLE);
        };
        let policy = policy_of(mount);
        let relative = under.trim_start_matches('/');
        let serve = |found: Box<files::Found>| (files::serve(request.method(), request.headers(), *found), policy);

        if relative.is_empty() || relative.ends_with('/') {
            return match files::lookup(&build, relative) {
                Lookup::Dir => match files::lookup(&build, &format!("{relative}index.html")) {
                    Lookup::File(found) => serve(found),
                    // A directory with no index: Caddy's file_server answered 404, with the portal's page.
                    Lookup::Dir | Lookup::Missing => self.error(StatusCode::NOT_FOUND),
                },
                Lookup::File(_) | Lookup::Missing => self.miss(&build, policy),
            };
        }
        match files::lookup(&build, relative) {
            Lookup::File(found) => return serve(found),
            Lookup::Dir => {
                if let Lookup::File(_) = files::lookup(&build, &format!("{relative}/index.html")) {
                    let mut reply = Reply::empty(StatusCode::PERMANENT_REDIRECT);
                    let query = request.uri().query().map_or_default(|q| format!("?{q}"));
                    set_location(&mut reply, &format!("{}/{query}", request.uri().path()));
                    return (reply, policy);
                }
            }
            Lookup::Missing => {}
        }
        match files::lookup(&build, &format!("{relative}.html")) {
            Lookup::File(found) => serve(found),
            Lookup::Dir | Lookup::Missing => self.miss(&build, policy),
        }
    }

    /// A miss under a feature's route: the build's own 404 page, else the portal's.
    fn miss<'a>(&'a self, build: &Path, policy: Policy<'a>) -> (Reply, Policy<'a>) {
        match files::lookup(build, "404.html") {
            Lookup::File(found) => (files::serve_as(StatusCode::NOT_FOUND, *found), policy),
            Lookup::Dir | Lookup::Missing => self.error(StatusCode::NOT_FOUND),
        }
    }

    fn portal(&self, request: &Request<()>, relative: &str) -> (Reply, Policy<'_>) {
        let site = fs::canonicalize(self.state.join("site")).ok();
        match site.map(|site| files::lookup(&site, relative)) {
            Some(Lookup::File(found)) => (
                files::serve(request.method(), request.headers(), *found),
                Policy::page(PORTAL_CSP),
            ),
            _ => self.error(StatusCode::NOT_FOUND),
        }
    }

    /// An error: the portal's page for it from `site/errors/`, or its status as plain text. Never a validator,
    /// never a range.
    fn error(&self, status: StatusCode) -> (Reply, Policy<'_>) {
        let csp = if status == StatusCode::FORBIDDEN {
            DENIED_CSP
        } else {
            PORTAL_CSP
        };
        let policy = Policy { csp, ..ERROR };
        let page = fs::canonicalize(self.state.join("site").join("errors"))
            .ok()
            .map(|errors| files::lookup(&errors, &format!("{}.html", status.as_u16())));
        match page {
            Some(Lookup::File(found)) => (files::serve_as(status, *found), policy),
            _ => (plain(status), policy),
        }
    }
}

fn policy_of(mount: &Mount) -> Policy<'_> {
    Policy {
        csp: &mount.csp,
        frame_same_origin: mount.frame_same_origin,
        error: false,
        stream: false,
    }
}

fn set_location(reply: &mut Reply, location: &str) {
    if let Ok(value) = HeaderValue::from_str(location) {
        reply.headers.insert(header::LOCATION, value);
    }
}

/// A status as plain text: `404 Not Found`.
fn plain(status: StatusCode) -> Reply {
    let mut reply = Reply::empty(status);
    reply.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    reply.body = Bytes::from(format!(
        "{} {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default()
    ));
    reply
}

/// Marks the response that becomes an event stream.
#[derive(Debug, Clone, Copy)]
struct Streams;

/// The common headers, on every response.
fn finish(reply: Reply, policy: Policy<'_>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(reply.body));
    *response.status_mut() = reply.status;
    let headers = response.headers_mut();
    *headers = reply.headers;
    let set = |headers: &mut HeaderMap, name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    };
    set(headers, header::CONTENT_SECURITY_POLICY, policy.csp);
    set(headers, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(
        headers,
        header::X_FRAME_OPTIONS,
        if policy.frame_same_origin { "SAMEORIGIN" } else { "DENY" },
    );
    set(headers, header::REFERRER_POLICY, "no-referrer");
    set(
        headers,
        header::HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    );
    set(
        headers,
        header::CACHE_CONTROL,
        if policy.error || policy.stream {
            "no-store"
        } else {
            "no-cache"
        },
    );
    if policy.stream {
        response.extensions_mut().insert(Streams);
    }
    response
}

/// Where the server listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    /// A unix socket at this path, mode 0600.
    Unix(PathBuf),
    /// `127.0.0.1` on this port.
    Tcp(u16),
}

/// Why the server could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The socket's directory could let another account replace the socket.
    #[error("the socket directory {0} must be this account's and not writable by others")]
    Directory(PathBuf),
    /// Binding, or anything else the operating system refused.
    #[error("{0}: {1}")]
    Io(String, io::Error),
}

/// Serves `site` on `listen` until SIGTERM, SIGINT or SIGHUP.
///
/// # Errors
///
/// When it cannot listen.
pub fn run(site: Site, listen: &Listen) -> Result<(), StartError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| StartError::Io("cannot start the runtime".to_owned(), e))?;
    runtime.block_on(async {
        let mut signals = Signals::new().map_err(|e| StartError::Io("cannot watch for signals".to_owned(), e))?;
        let bound = bind(listen).await?;
        serve_on(Arc::new(site), bound, async move {
            signals.next().await;
        })
        .await;
        Ok(())
    })
}

/// The stop signals, TERM, INT and HUP, watched from the moment this is made: one that arrives before anything
/// waits on it is kept, not lost. Needs a running Tokio runtime.
#[derive(Debug)]
pub struct Signals {
    term: tokio::signal::unix::Signal,
    int: tokio::signal::unix::Signal,
    hup: tokio::signal::unix::Signal,
}

impl Signals {
    /// Starts watching.
    ///
    /// # Errors
    ///
    /// When the runtime cannot install a handler.
    pub fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            term: signal(SignalKind::terminate())?,
            int: signal(SignalKind::interrupt())?,
            hup: signal(SignalKind::hangup())?,
        })
    }

    /// The next one to arrive, by its name without `SIG`.
    pub async fn next(&mut self) -> &'static str {
        tokio::select! {
            _ = self.term.recv() => "TERM",
            _ = self.int.recv() => "INT",
            _ = self.hup.recv() => "HUP",
        }
    }
}

/// A listener that is bound and not yet served: [`bind`] then [`serve_on`].
#[derive(Debug)]
pub struct Bound(Listener);

#[derive(Debug)]
enum Listener {
    Unix(UnixListener, PathBuf),
    Tcp(TcpListener),
}

fn bind_unix(socket: &Path) -> Result<Listener, StartError> {
    let io = |what: &str| {
        let what = format!("{what} {}", socket.display());
        move |e| StartError::Io(what, e)
    };
    let directory = socket.parent().unwrap_or_else(|| Path::new("/"));
    let temporary = directory.join(format!(".lookingglass-http.{}.sock", std::process::id()));
    let _ignored = fs::remove_file(&temporary);
    let listener = UnixListener::bind(&temporary).map_err(io("cannot listen on"))?;
    let refuse = |error| {
        let _ignored = fs::remove_file(&temporary);
        error
    };
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
        .map_err(io("cannot set the mode of"))
        .map_err(refuse)?;
    let mine = fs::metadata(&temporary)
        .map_err(io("cannot read"))
        .map_err(refuse)?
        .uid();
    let dir = fs::metadata(directory)
        .map_err(io("cannot read the directory of"))
        .map_err(refuse)?;
    if dir.uid() != mine || dir.mode() & 0o022 != 0 {
        return Err(refuse(StartError::Directory(directory.to_path_buf())));
    }
    fs::rename(&temporary, socket)
        .map_err(io("cannot put in place"))
        .map_err(refuse)?;
    Ok(Listener::Unix(listener, socket.to_path_buf()))
}

/// Binds `listen`: the unix socket, mode 0600 in a directory only this account can write, or `127.0.0.1:PORT`.
///
/// # Errors
///
/// When it cannot listen.
pub async fn bind(listen: &Listen) -> Result<Bound, StartError> {
    Ok(Bound(match listen {
        Listen::Unix(socket) => bind_unix(socket)?,
        Listen::Tcp(port) => Listener::Tcp(
            TcpListener::bind(("127.0.0.1", *port))
                .await
                .map_err(|e| StartError::Io(format!("cannot listen on 127.0.0.1:{port}"), e))?,
        ),
    }))
}

/// Serves `site` on `bound` until `stop` completes; then removes the socket, ends the event streams and gives the
/// open connections a few seconds to finish.
pub async fn serve_on(site: Arc<Site>, bound: Bound, stop: impl Future<Output = ()>) {
    let Bound(listener) = bound;
    site.events.watch();
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    let mut connections = tokio::task::JoinSet::new();
    tokio::pin!(stop);
    loop {
        let Ok(permit) = Arc::clone(&slots).acquire_owned().await else {
            break;
        };
        let accepted = tokio::select! {
            () = &mut stop => break,
            accepted = accept(&listener) => accepted,
        };
        let Some((io, remote)) = accepted else {
            continue;
        };
        let site = Arc::clone(&site);
        connections.spawn(async move {
            let service = service_fn(move |request| handle(Arc::clone(&site), request, remote.clone()));
            let _ignored = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIMEOUT)
                .max_buf_size(HEADER_BYTES)
                .max_headers(HEADER_FIELDS)
                .serve_connection(io, service)
                .await;
            drop(permit);
        });
        while connections.try_join_next().is_some() {}
    }
    if let Listener::Unix(_, socket) = &listener {
        let _ignored = fs::remove_file(socket);
    }
    // Every stream ends now, so the grace period is not spent waiting on them.
    site.events.close();
    let _ignored = tokio::time::timeout(GRACE, async { while connections.join_next().await.is_some() {} }).await;
}

type Io = TokioIo<Box<dyn Stream>>;

trait Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Stream for T {}

async fn accept(listener: &Listener) -> Option<(Io, String)> {
    match listener {
        Listener::Unix(listener, _) => {
            let (stream, _) = listener.accept().await.ok()?;
            Some((TokioIo::new(Box::new(stream)), String::new()))
        }
        Listener::Tcp(listener) => {
            let (stream, peer) = listener.accept().await.ok()?;
            Some((TokioIo::new(Box::new(stream)), peer.ip().to_string()))
        }
    }
}

async fn handle(
    site: Arc<Site>,
    request: Request<Incoming>,
    remote: String,
) -> Result<Response<events::Body>, Infallible> {
    let started = Instant::now();
    // The body is never read: no route takes one.
    let (parts, _body) = request.into_parts();
    let request = Request::from_parts(parts, ());
    let asked = Arc::clone(&site);
    let (request, answered) = tokio::task::spawn_blocking(move || {
        let answered = asked.respond(&request);
        (request, answered)
    })
    .await
    .unwrap_or_else(|_| {
        let request = Request::new(());
        let answered = (finish(plain(StatusCode::INTERNAL_SERVER_ERROR), ERROR), String::new());
        (request, answered)
    });
    let (response, login) = answered;
    let streams = response.extensions().get::<Streams>().is_some() && request.method() == Method::GET;
    let (parts, full) = response.into_parts();
    let response = if !streams {
        Response::from_parts(parts, events::Body::Full(full))
    } else if let Some(stream) = site.events.open() {
        Response::from_parts(parts, stream)
    } else {
        // STREAMS are open: the page polls instead.
        let (parts, full) = finish(plain(StatusCode::SERVICE_UNAVAILABLE), ERROR).into_parts();
        Response::from_parts(parts, events::Body::Full(full))
    };
    log(&request, &remote, &response, &login, started.elapsed());
    Ok(response)
}

/// The access log line, the shape Caddy wrote, on standard output.
fn log(request: &Request<()>, remote: &str, response: &Response<events::Body>, login: &str, took: Duration) {
    use hyper::body::Body as _;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let host = request
        .headers()
        .get(header::HOST)
        .map_or_default(|h| String::from_utf8_lossy(h.as_bytes()).into_owned());
    let size = response.body().size_hint().exact().unwrap_or_default();
    let line = serde_json::json!({
        "level": "info",
        "ts": now,
        "logger": "http.log.access",
        "msg": "handled request",
        "request": {
            "remote_ip": remote,
            "proto": format!("{:?}", request.version()),
            "method": request.method().as_str(),
            "host": host,
            "uri": request.uri().to_string(),
        },
        "duration": took.as_secs_f64(),
        "size": size,
        "status": response.status().as_u16(),
        "login": login,
    });
    let mut out = io::stdout().lock();
    let _ignored = writeln!(out, "{line}");
}

#[cfg(test)]
mod tests;
