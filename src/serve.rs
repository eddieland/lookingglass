//! `lookingglass serve`: the scheduler and the HTTP server in one process, PR 13 of design/rust.md, in place of
//! `lg_cmd_serve` (lib/serve.sh).
//!
//! It takes `<state>/serve.pid` (the shell's lock, so the two can never run at once), renders the portal pages,
//! binds the socket or port and serves on it from a Tokio task, while the scheduler starts each feature's build
//! when it is due. A build is a child process, `lookingglass debug build-feature <name>`, one at a time per feature:
//! a slow or hung build of one never holds up the others. The children's pids are kept in `<state>/serve.jobs`, so
//! that a start after this process was killed with SIGKILL can stop the builds it orphaned.
//!
//! TERM, INT and HUP stop it cleanly: the running builds first (each is given five seconds to clean up after
//! itself), then the server, then the lock goes, and it exits 0. Anything that keeps it from serving is exit 1.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::build::{self, log};
use crate::config::Config;
use crate::feature::Feature;
use crate::process;
use crate::web;

/// How often the scheduler looks at its builds and the clock.
const TICK: Duration = Duration::from_secs(1);
/// How long a stopped build has to clean up after itself before it is killed.
const BUILD_GRACE: Duration = Duration::from_secs(5);

/// What `serve` needs beyond the config and the features.
#[derive(Debug)]
pub struct Setup {
    /// The checkout: its `site/` has the portal's templates and assets.
    pub root: PathBuf,
    /// The binary to run the builds with: this one.
    pub exe: PathBuf,
    /// The environment the builds see on top of this process's: [`crate::cli`]'s `build_env`.
    pub env: Vec<(OsString, OsString)>,
}

/// Runs until a stop signal (exit 0) or until it cannot serve (exit 1).
pub fn run(config: &Config, features: &[Feature], setup: &Setup) -> u8 {
    build::timestamp_logs();
    let state = config.state().to_path_buf();
    if let Err(error) = fs::create_dir_all(&state) {
        log(&format!(
            "cannot create the state directory {}: {error}",
            state.display()
        ));
        return 1;
    }
    // Tightens a directory made before the umask was set.
    let _ignored = fs::set_permissions(&state, fs::Permissions::from_mode(0o700));
    let lock = match Lock::take(&state.join("serve.pid")) {
        Ok(lock) => lock,
        Err(holder) => {
            log(&format!(
                "serve is already running (pid {}, from {})",
                holder.as_deref().unwrap_or("unknown"),
                state.join("serve.pid").display()
            ));
            return 1;
        }
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
        log("cannot start the runtime");
        return 1;
    };
    let code = runtime.block_on(serve(config, features, setup, &state));
    drop(lock);
    log(&format!("exit {code}"));
    code
}

async fn serve(config: &Config, features: &[Feature], setup: &Setup, state: &Path) -> u8 {
    // Watched from here on, so a signal during the start is kept and acted on once it is done.
    let mut signals = match web::Signals::new() {
        Ok(signals) => signals,
        Err(error) => {
            log(&format!("cannot watch for signals: {error}"));
            return 1;
        }
    };
    replace(&state.join("serve.started"), &format!("{}\n", now()));
    if let Err(error) = crate::render::site(&setup.root, state, config, features) {
        log(&format!(
            "the portal site could not be built; serving what is already there: {error}"
        ));
    }
    reap(state);

    let mode = crate::status::listen_mode(config);
    let listen = if mode == "tcp" {
        let Some(port) = config.get("PORT").and_then(|port| port.parse().ok()) else {
            log("PORT is not a port");
            return 1;
        };
        web::Listen::Tcp(port)
    } else {
        let socket = PathBuf::from(config.get("SOCKET_PATH").unwrap_or_default());
        if let Some(dir) = socket.parent().filter(|dir| !dir.is_dir()) {
            // The socket's directory, private like the socket.
            if fs::create_dir_all(dir)
                .and_then(|()| fs::set_permissions(dir, fs::Permissions::from_mode(0o700)))
                .is_err()
            {
                log(&format!("cannot create the socket directory {}", dir.display()));
                return 1;
            }
        }
        web::Listen::Unix(socket)
    };
    let bound = match web::bind(&listen).await {
        Ok(bound) => bound,
        Err(error) => {
            log(&format!("the HTTP server cannot start: {error}"));
            return 1;
        }
    };
    match &listen {
        web::Listen::Unix(socket) => log(&format!(
            "serving on unix socket {} (pid {})",
            socket.display(),
            std::process::id()
        )),
        web::Listen::Tcp(port) => log(&format!("serving on 127.0.0.1:{port} (pid {})", std::process::id())),
    }

    let (stop, stopped) = tokio::sync::watch::channel(false);
    let site = Arc::new(web::Site::new(config, features));
    let server = tokio::spawn(web::serve_on(site, bound, async move {
        let mut stopped = stopped;
        let _ignored = stopped.wait_for(|stop| *stop).await;
    }));

    let mut jobs = Jobs::new(features, setup, state);
    let signal = tokio::select! {
        signal = signals.next() => signal,
        () = jobs.schedule() => "",
    };
    log(&format!("got SIG{signal}, stopping"));
    jobs.stop().await;
    let _ignored = stop.send(true);
    let _ignored = server.await;
    0
}

/// `<state>/serve.pid`, created with `O_EXCL` and holding this process's pid; removed on drop if it still does.
#[derive(Debug)]
struct Lock(PathBuf);

impl Lock {
    /// Takes the lock, or gives the pid of the `serve` that holds it (`None` when that cannot be read).
    fn take(path: &Path) -> Result<Self, Option<String>> {
        let me = std::process::id().to_string();
        let mut holder = None;
        for _ in 0..3 {
            if write_new(path, &format!("{me}\n")).is_ok() {
                return Ok(Self(path.to_path_buf()));
            }
            let read = || {
                fs::read_to_string(path)
                    .ok()
                    .map(|text| text.trim().to_owned())
                    .filter(|pid| !pid.is_empty())
            };
            holder = read();
            if holder.is_none() {
                // The holder may be between creating the file and writing to it.
                std::thread::sleep(Duration::from_secs(1));
                holder = read();
            }
            if holder.as_deref().is_some_and(|pid| pid != me && is_serve(pid)) {
                return Err(holder);
            }
            // Stale. Moved aside in one rename, then checked to be the file that was judged, not a fresh one
            // that another starter wrote in between.
            let aside = path.with_extension(format!("pid.stale.{me}"));
            if fs::rename(path, &aside).is_err() {
                continue;
            }
            let judged = fs::read_to_string(&aside).map(|text| text.trim().to_owned()).ok();
            if judged != holder {
                let _ignored = fs::hard_link(&aside, path);
                let _ignored = fs::remove_file(&aside);
                return Err(read());
            }
            let _ignored = fs::remove_file(&aside);
        }
        Err(holder)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let mine = fs::read_to_string(&self.0).is_ok_and(|text| text.trim() == std::process::id().to_string());
        if mine {
            let _ignored = fs::remove_file(&self.0);
        }
    }
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write as _;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Writes `file` through a temporary file and one rename.
fn replace(file: &Path, text: &str) {
    let temporary = file.with_extension(format!("tmp.{}", std::process::id()));
    if fs::write(&temporary, text).is_ok() && fs::rename(&temporary, file).is_err() {
        let _ignored = fs::remove_file(&temporary);
    }
}

/// The command line of `pid`, if it is running.
fn args_of(pid: &str) -> Option<String> {
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    process::run("ps", &["-p", pid, "-o", "args="])
        .filter(|ran| ran.success)
        .map(|ran| ran.text().to_owned())
        .filter(|args| !args.is_empty())
}

/// Whether `pid` is a running `lookingglass serve`. The command line is checked because a pid file survives a
/// reboot and the number gets reused.
fn is_serve(pid: &str) -> bool {
    args_of(pid).is_some_and(|args| args.contains("lookingglass serve"))
}

/// Stops what an earlier `serve` killed with SIGKILL left running: the shell supervisor's server child (in
/// `http.pid`, or `caddy.pid` from before Caddy's removal) and this one's build children (in `serve.jobs`).
fn reap(state: &Path) {
    for file in ["http.pid", "caddy.pid", "serve.jobs"] {
        let path = state.join(file);
        let pids = fs::read_to_string(&path).unwrap_or_default();
        let _ignored = fs::remove_file(&path);
        for pid in pids.lines().map(str::trim) {
            let Some(args) = args_of(pid) else {
                continue;
            };
            let ours = if file == "serve.jobs" {
                args.contains("debug build-feature")
            } else {
                (args.contains("caddy") && args.contains("Caddyfile")) || args.ends_with("lookingglass http")
            };
            if ours {
                log(&format!("stopping a process left over from an earlier run (pid {pid})"));
                let Ok(pid) = pid.parse() else {
                    continue;
                };
                stop_tree(pid, None, BUILD_GRACE);
            }
        }
    }
}

/// The pids of `root` and every process under it: a ps walk, as `lg_descendants` does.
fn descendants(root: u32) -> Vec<u32> {
    let table = process::run("ps", &["-A", "-o", "pid=,ppid="]).map_or_default(|ran| ran.stdout);
    let pairs: Vec<(u32, u32)> = table
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?))
        })
        .collect();
    let mut all = vec![root];
    let mut grew = true;
    while grew {
        grew = false;
        for (pid, parent) in &pairs {
            if !all.contains(pid) && all.contains(parent) {
                all.push(*pid);
                grew = true;
            }
        }
    }
    all
}

fn signal(name: &str, pids: &[u32]) {
    if pids.is_empty() {
        return;
    }
    let mut args = vec!["-s".to_owned(), name.to_owned(), "--".to_owned()];
    args.extend(pids.iter().map(u32::to_string));
    let _ignored = Command::new("kill")
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn running(pid: u32) -> bool {
    process::run("kill", &["-s", "0", &pid.to_string()]).is_some_and(|ran| ran.success)
}

/// TERM to `pid` and its descendants, up to `grace` for them to go, then KILL to what is left: `lg_stop_tree`.
/// When `pid` is this process's own child, `child` reaps it, so that it is not counted alive as a zombie.
fn stop_tree(pid: u32, mut child: Option<&mut Child>, grace: Duration) {
    let all = descendants(pid);
    signal("TERM", &all);
    let deadline = Instant::now() + grace;
    loop {
        let top_gone = child
            .as_mut()
            .map_or_else(|| !running(pid), |c| matches!(c.try_wait(), Ok(Some(_))));
        let rest_gone = all.iter().filter(|p| **p != pid).all(|p| !running(*p));
        if (top_gone && rest_gone) || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    signal("KILL", &all);
    if let Some(child) = child {
        let _ignored = child.wait();
    }
}

/// Seconds since the epoch, as `lg_now` gives them.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One feature's place in the schedule.
#[derive(Debug)]
struct Slot {
    name: String,
    every: u64,
    next: u64,
    job: Option<Child>,
}

impl Slot {
    /// Whether the build is due at `now`. When the clock went backwards by more than an interval, the next build
    /// is one interval from now, not a wait for the clock to catch up.
    const fn due(&mut self, now: u64) -> bool {
        if self.next.saturating_sub(now) > self.every {
            self.next = now + self.every;
        }
        now >= self.next
    }
}

/// The schedule and its running builds.
#[derive(Debug)]
struct Jobs<'a> {
    slots: Vec<Slot>,
    setup: &'a Setup,
    state: &'a Path,
}

impl<'a> Jobs<'a> {
    /// Every feature, smallest interval first (directory order breaks a tie), each due at once.
    fn new(features: &[Feature], setup: &'a Setup, state: &'a Path) -> Self {
        let mut slots: Vec<Slot> = features
            .iter()
            .map(|feature| Slot {
                name: feature.name.clone(),
                every: feature.interval,
                next: 0,
                job: None,
            })
            .collect();
        slots.sort_by_key(|slot| slot.every);
        Self { slots, setup, state }
    }

    /// Runs the schedule; never returns.
    #[expect(
        clippy::infinite_loop,
        reason = "it ends when the select on the stop signal drops it"
    )]
    async fn schedule(&mut self) {
        loop {
            let now = now();
            let setup = self.setup;
            let mut changed = false;
            for slot in &mut self.slots {
                if let Some(job) = slot.job.as_mut() {
                    // Still building: this feature waits, the others do not. The build has logged its outcome.
                    if matches!(job.try_wait(), Ok(None)) {
                        continue;
                    }
                    slot.job = None;
                    changed = true;
                }
                if !slot.due(now) {
                    continue;
                }
                slot.next = now + slot.every;
                match spawn(setup, &slot.name) {
                    Ok(child) => slot.job = Some(child),
                    Err(error) => log(&format!("{}: cannot start its build: {error}", slot.name)),
                }
                changed = true;
            }
            if changed {
                self.record();
            }
            tokio::time::sleep(TICK).await;
        }
    }

    /// `serve.jobs`: the pids of the running builds.
    fn record(&self) {
        let pids = self
            .slots
            .iter()
            .filter_map(|slot| slot.job.as_ref())
            .fold(String::new(), |mut pids, job| {
                pids.push_str(&job.id().to_string());
                pids.push('\n');
                pids
            });
        replace(&self.state.join("serve.jobs"), &pids);
    }

    /// Stops every running build. A build stopped with TERM removes its own lock; one that had to be killed
    /// leaves it, so it is removed here, but only when it names the build: a scheduled job still in its
    /// fingerprint command holds no lock, and one on its feature then belongs to another, hand-run build.
    async fn stop(&mut self) {
        for slot in &mut self.slots {
            let Some(mut job) = slot.job.take() else {
                continue;
            };
            let lock = self.state.join("build").join(format!("{}.lock", slot.name));
            let holder = fs::read_to_string(lock.join("pid"))
                .map(|text| text.trim().to_owned())
                .ok();
            let pid = job.id();
            let name = slot.name.clone();
            let state = self.state.to_path_buf();
            let _ignored = tokio::task::spawn_blocking(move || {
                stop_tree(pid, Some(&mut job), BUILD_GRACE);
                if holder.as_deref() == Some(&pid.to_string()) {
                    let www = state.join("www").join(&name);
                    build::remove_tmp(&www);
                    let _ignored = fs::remove_file(state.join("build").join(format!("{name}.meta")));
                    let _ignored = fs::remove_dir_all(&lock);
                }
            })
            .await;
        }
        let _ignored = fs::remove_file(self.state.join("serve.jobs"));
    }
}

/// Starts one build of `name`: `lookingglass debug build-feature <name>`, in a process group of its own.
fn spawn(setup: &Setup, name: &str) -> io::Result<Child> {
    let mut command = Command::new(&setup.exe);
    command
        .args(["debug", "build-feature", name])
        .envs(setup.env.iter().map(|(k, v)| (k, v)))
        .env("LG_LOG_TS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // A terminal's Ctrl-C reaches this process, which then stops the builds itself.
        .process_group(0);
    command.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(every: u64, next: u64) -> Slot {
        Slot {
            name: "f".to_owned(),
            every,
            next,
            job: None,
        }
    }

    #[test]
    fn a_feature_is_due_at_its_time() {
        let mut slot = slot(60, 1000);
        assert!(!slot.due(999), "a second early");
        assert!(slot.due(1000), "on time");
        assert!(slot.due(5000), "late");
    }

    #[test]
    fn a_clock_that_goes_backwards_waits_one_interval_at_most() {
        let mut far = slot(60, 10_000);
        assert!(!far.due(1000), "the clock jumped back 9000 s");
        assert_eq!(far.next, 1060, "the build is one interval away, not 9000 s");
        let mut near = slot(60, 1030);
        assert!(!near.due(1000), "less than an interval back");
        assert_eq!(near.next, 1030, "is left as it was");
    }

    #[test]
    fn the_lock_is_exclusive_and_freed_on_drop() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("serve.pid");
        let lock = Lock::take(&path).expect("taken");
        assert_eq!(
            fs::read_to_string(&path).expect("read").trim(),
            std::process::id().to_string(),
            "it holds this pid"
        );
        drop(lock);
        assert!(!path.exists(), "removed on drop");
    }

    #[test]
    fn a_stale_lock_is_replaced() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("serve.pid");
        // Not a serve: this test's own pid is someone else's here, and pid 1 is init.
        fs::write(&path, "1\n").expect("written");
        let lock = Lock::take(&path).expect("taken over");
        assert_eq!(
            fs::read_to_string(&path).expect("read").trim(),
            std::process::id().to_string(),
            "it holds this pid now"
        );
        drop(lock);
    }

    #[test]
    fn a_lock_that_is_no_longer_ours_is_left() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("serve.pid");
        let lock = Lock::take(&path).expect("taken");
        fs::write(&path, "1\n").expect("replaced by another");
        drop(lock);
        assert!(path.exists(), "another's lock is not removed");
    }
}
