//! `lookingglass serve`: the scheduler and the HTTP server in one process, PR 13 of design/rust.md, in place of
//! `lg_cmd_serve` (lib/serve.sh).
//!
//! It takes `<state>/serve.pid` (the shell's lock, so the two can never run at once), renders the portal pages,
//! binds the socket or port and serves on it from a Tokio task, while the scheduler starts each feature's build
//! when it is due. A build is a child process, `lookingglass debug build-feature <name>`, one at a time per feature:
//! a slow or hung build of one never holds up the others. The children's pids are kept in `<state>/serve.jobs`, so
//! that a start after this process was killed with SIGKILL can stop the builds it orphaned.
//!
//! TERM and INT stop it cleanly: the running builds first (each is given five seconds to clean up after itself),
//! then the server, then the lock goes, and it exits 0. Anything that keeps it from serving is exit 1.
//!
//! HUP is the handover (design/rust.md, "Update without downtime"): this process replaces itself with a candidate
//! binary, by default itself, without closing the listener and without a moment when nothing accepts. In order:
//!
//! 1. the candidate, named in `<state>/reload.candidate` by `lookingglass reload`, must be a file this account owns
//!    and no one else can write, and `<candidate> selfcheck` must pass; otherwise nothing changes;
//! 2. no new build starts, running ones get 30 seconds to finish and are then cancelled;
//! 3. the server stops accepting and answers what is in flight;
//! 4. the candidate is exec'd as `serve` with the listener inherited, so the pid launchd watches stays and the
//!    connections that arrive meanwhile wait in the kernel's queue. If the exec fails, this process serves on.
//!
//! The process the handover started probes itself through the live listener ([`crate::probe`]) and exits 1 if
//! that has not passed within 30 seconds. `<state>/reload.result` says how a handover ended: `ok …`, `refused …` or
//! `failed …`.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use crate::build::{self, log};
use crate::config::Config;
use crate::feature::Feature;
use crate::logfile;
use crate::process;
use crate::releases::{Mark, Releases};
use crate::updater::{Found, Mode, Record, Timer};
use crate::web;

/// How often the scheduler looks at its builds and the clock.
const TICK: Duration = Duration::from_secs(1);
/// How long a stopped build has to clean up after itself before it is killed.
const BUILD_GRACE: Duration = Duration::from_secs(5);
/// How long a handover waits for the running builds before it cancels them; `LG_HANDOVER_DRAIN` (seconds) is the
/// tests' way to shorten it.
const DRAIN: Duration = Duration::from_secs(30);
/// How long a candidate's `selfcheck` may take.
const SELFCHECK: Duration = Duration::from_secs(60);
/// How long the process a handover started has to pass its probe.
const PROBE: Duration = Duration::from_secs(30);

/// What `serve` needs beyond the config and the features.
#[derive(Debug)]
pub struct Setup {
    /// The checkout: its `site/` has the portal's templates and assets.
    pub root: PathBuf,
    /// The binary to run the builds with: this one.
    pub exe: PathBuf,
    /// The environment the builds see on top of this process's: [`crate::cli`]'s `build_env`.
    pub env: Vec<(OsString, OsString)>,
    /// Where applied releases go.
    pub releases: Releases,
    /// Where Node is, for a release that pins another one.
    pub cache: PathBuf,
    /// The log that launchd writes, where launchd is the service manager.
    pub log: Option<PathBuf>,
}

/// How long a release that was handed over to must run, once it has passed its probe, before it becomes `current`.
const SETTLE: Duration = Duration::from_secs(60);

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

/// Makes everything ready and listens: where, the listener, the signals, and whether an earlier version handed over.
async fn start(
    config: &Config,
    features: &[Feature],
    setup: &Setup,
    state: &Path,
) -> Result<(web::Listen, web::Bound, web::Signals, bool), String> {
    // First, before any thread starts: listenfd takes its variables out of the environment.
    let listen = web::Listen::from_config(config)?;
    let handed_over = web::handed_over();
    let inherited = inherited(&listen);
    // Watched from here on, so a signal during the start is kept and acted on once it is done.
    let signals = web::Signals::new().map_err(|error| format!("cannot watch for signals: {error}"))?;
    replace(&state.join("serve.started"), &format!("{}\n", now()));
    let build = crate::version::BuildInfo::current().build;
    replace(&state.join("serve.build"), &format!("{build}\n"));
    if let Err(error) = crate::render::site(&setup.root, state, config, features) {
        log(&format!(
            "the portal site could not be built; serving what is already there: {error}"
        ));
    }
    reap(state);

    let bound = match inherited {
        Some(bound) => bound,
        None => bind(&listen).await?,
    };
    let how = if handed_over { "handed over" } else { "serving" };
    match &listen {
        web::Listen::Unix(socket) => log(&format!(
            "{how} on unix socket {} (pid {})",
            socket.display(),
            std::process::id()
        )),
        web::Listen::Tcp(port) => log(&format!("{how} on 127.0.0.1:{port} (pid {})", std::process::id())),
    }
    Ok((listen, bound, signals, handed_over))
}

async fn serve(config: &Config, features: &[Feature], setup: &Setup, state: &Path) -> u8 {
    let (listen, bound, mut signals, handed_over) = match start(config, features, setup, state).await {
        Ok(started) => started,
        Err(message) => {
            log(&message);
            return 1;
        }
    };
    let mut server = Server::start(config, features, bound);
    let mut jobs = Jobs::new(features, setup, state);
    let mut probing = handed_over;
    // Set while this is an applied release that is not `current` yet: when it may become it.
    let applied = Releases::of(&setup.exe);
    let mut settled: Option<Instant> = None;
    let mut timer = Timer::new(config, setup.releases.clone(), setup.cache.clone());
    if timer.mode() != Mode::Off {
        log(&format!(
            "AUTO_UPDATE={}: looking for newer releases",
            timer.mode().word()
        ));
    }
    let mut looking = Box::pin(timer.next());
    // The release the timer has just named in `reload.candidate`.
    let mut offered: Option<u64> = None;
    let probe = self_probe(&listen, config, features);
    tokio::pin!(probe);
    loop {
        let signal = tokio::select! {
            signal = signals.next() => signal,
            () = jobs.schedule() => "",
            () = tend_log(setup.log.as_deref()) => "",
            // Not while this process is on trial itself: it must become current, or not, first.
            found = &mut looking, if !probing && settled.is_none() => {
                drop(looking);
                timer.record(state, &found);
                looking = Box::pin(timer.next());
                let Found::Staged(build, binary) = found else {
                    continue;
                };
                replace(&state.join("reload.candidate"), &format!("{}\n", binary.display()));
                offered = Some(build);
                "HUP"
            }
            () = until(settled), if settled.is_some() => {
                settled = None;
                make_current(applied.as_ref());
                continue;
            }
            passed = &mut probe, if probing => {
                probing = false;
                if passed {
                    settled = begin_trial(applied.as_ref(), state);
                    continue;
                }
                log("stopping: the process a handover started must pass its probe");
                jobs.stop().await;
                if let Some(bound) = server.finish().await {
                    bound.close();
                }
                return 1;
            }
        };
        if signal == "HUP" {
            let offered = offered.take();
            log(if offered.is_some() {
                "handing over to the new release"
            } else {
                "got SIGHUP, handing over"
            });
            match handover(config, features, &setup.exe, &mut jobs, server, &mut signals).await {
                Handover::Refused(serving) => {
                    server = serving;
                    if let Some(build) = offered {
                        // Not again in five minutes: `update apply --retry` is the way to insist.
                        let _ignored = setup.releases.mark(build, Mark::Tried);
                    }
                    continue;
                }
                Handover::Stop(code) => return code,
            }
        }
        log(&format!("got SIG{signal}, stopping"));
        jobs.stop().await;
        if let Some(bound) = server.finish().await {
            bound.close();
        }
        stopped_cleanly(applied.as_ref());
        return 0;
    }
}

/// The listener an earlier version handed over, if it is where the config says to listen.
fn inherited(listen: &web::Listen) -> Option<web::Bound> {
    match web::Bound::inherited(listen) {
        Ok(Some(bound)) if bound.is_at(listen) => Some(bound),
        Ok(Some(bound)) => {
            log("the listener handed over is not where the config says to listen: binding afresh");
            bound.close();
            None
        }
        Ok(None) => None,
        Err(error) => {
            log(&format!(
                "the listener handed over cannot be used ({error}): binding afresh"
            ));
            None
        }
    }
}

/// The probe has passed. If this is an applied release that is not `current` yet: when it may become it.
fn begin_trial(applied: Option<&(Releases, u64)>, state: &Path) -> Option<Instant> {
    let (releases, build) = applied?;
    if releases.current() == Some(*build) {
        return None;
    }
    Record::applied(state);
    Some(Instant::now() + settle())
}

/// Makes the applied release this process is the one a restart starts.
fn make_current(applied: Option<&(Releases, u64)>) {
    let Some((releases, build)) = applied else {
        return;
    };
    match releases.flip(*build, now()) {
        Ok(()) => log(&format!("build {build} is current: a restart starts it from now on")),
        Err(error) => log(&format!("build {build} cannot be made current: {error}")),
    }
}

/// Stopped, not crashed: neither the shim's count nor the mark may hold it against the applied release this is.
fn stopped_cleanly(applied: Option<&(Releases, u64)>) {
    if let Some((releases, build)) = applied {
        releases.stopped_cleanly();
        if releases.mark_of(*build) == Some(Mark::Tried) {
            releases.unmark(*build);
        }
    }
}

/// [`SETTLE`], or the seconds in `LG_SETTLE`, for the tests.
fn settle() -> Duration {
    std::env::var("LG_SETTLE")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .map_or(SETTLE, Duration::from_secs)
}

/// Keeps the service log private and small, looking once a minute; never returns.
///
/// `LG_LOG_MAX` is the size in bytes, for the tests.
#[expect(
    clippy::infinite_loop,
    reason = "it ends when the select on the stop signal drops it"
)]
async fn tend_log(log_file: Option<&Path>) {
    let Some(file) = log_file else {
        return std::future::pending().await;
    };
    let max = std::env::var("LG_LOG_MAX")
        .ok()
        .and_then(|bytes| bytes.parse().ok())
        .unwrap_or(logfile::MAX);
    let mut failed = false;
    loop {
        match logfile::tend(file, max) {
            Ok(true) => log("the log was over its size: the one before is beside this one, as .log.1"),
            Err(error) if !failed => {
                failed = true;
                log(&format!("the log cannot be rotated: {error}"));
            }
            Ok(false) | Err(_) => {}
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

/// Waits for `at`; for ever if there is none.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

/// Binds `listen`, making a unix socket's directory first.
async fn bind(listen: &web::Listen) -> Result<web::Bound, String> {
    if let web::Listen::Unix(socket) = listen
        && let Some(dir) = socket.parent().filter(|dir| !dir.is_dir())
    {
        // The socket's directory, private like the socket.
        fs::create_dir_all(dir)
            .and_then(|()| fs::set_permissions(dir, fs::Permissions::from_mode(0o700)))
            .map_err(|_| format!("cannot create the socket directory {}", dir.display()))?;
    }
    web::bind(listen)
        .await
        .map_err(|error| format!("the HTTP server cannot start: {error}"))
}

/// After a handover: [`crate::probe::ask`] through the live listener until it passes, for up to [`PROBE`]. Writes
/// the outcome to `reload.result` and says whether it passed.
async fn self_probe(listen: &web::Listen, config: &Config, features: &[Feature]) -> bool {
    let state = config.state();
    let deadline = Instant::now() + PROBE;
    loop {
        let checks = crate::probe::ask(listen, config, features).await;
        if crate::probe::passed(&checks) {
            let version = crate::version::BuildInfo::current().line(false);
            log(&format!("handover done: {version} passed its probe"));
            replace(&state.join("reload.result"), &format!("ok {version}\n"));
            return true;
        }
        if Instant::now() >= deadline {
            for check in checks.iter().filter(|check| !check.passed) {
                log(&format!("probe: FAIL {}", check.text));
            }
            replace(
                &state.join("reload.result"),
                "failed: the new process did not pass its probe\n",
            );
            return false;
        }
        tokio::time::sleep(TICK).await;
    }
}

/// The HTTP server, running as a task of the runtime.
#[derive(Debug)]
struct Server {
    stop: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<web::Bound>,
}

impl Server {
    /// Serves a fresh site for `config` and `features` on `bound`.
    fn start(config: &Config, features: &[Feature], bound: web::Bound) -> Self {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let site = Arc::new(web::Site::new(config, features));
        let task = tokio::spawn(web::serve_on(site, bound, async move {
            let mut stopped = stopped;
            let _ignored = stopped.wait_for(|stop| *stop).await;
        }));
        Self { stop, task }
    }

    /// Stops accepting, lets what is in flight finish, and gives the listener back (`None` if the task failed).
    async fn finish(self) -> Option<web::Bound> {
        self.stop.send_replace(true);
        self.task.await.ok()
    }
}

/// How a handover ended without an exec.
#[derive(Debug)]
enum Handover {
    /// Nothing changed, or the exec failed: this process serves on.
    Refused(Server),
    /// A stop signal came during it, or the server could not be got back: exit with this code.
    Stop(u8),
}

async fn handover(
    config: &Config,
    features: &[Feature],
    exe: &Path,
    jobs: &mut Jobs<'_>,
    server: Server,
    signals: &mut web::Signals,
) -> Handover {
    let state = config.state();
    let refuse = |server, reason: &str| {
        log(&format!("handover refused: {reason}"));
        replace(&state.join("reload.result"), &format!("refused: {reason}\n"));
        Handover::Refused(server)
    };
    let candidate = match candidate(state) {
        Ok(candidate) => candidate,
        Err(reason) => return refuse(server, &reason),
    };
    let checked = candidate.clone();
    let selfcheck = tokio::task::spawn_blocking(move || selfcheck(&checked)).await;
    match selfcheck {
        Ok(Ok(())) => {}
        Ok(Err(reason)) => return refuse(server, &format!("{}: {reason}", candidate.display())),
        Err(_) => return refuse(server, "the selfcheck could not be run"),
    }
    if stop_pending(signals).await {
        return stop_now(jobs, server).await;
    }

    let drain = std::env::var("LG_HANDOVER_DRAIN")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .map_or(DRAIN, Duration::from_secs);
    log(&format!(
        "handover to {}: no new builds; waiting up to {} s for the running ones",
        candidate.display(),
        drain.as_secs()
    ));
    jobs.drain(drain).await;
    jobs.stop().await;
    let Some(bound) = server.finish().await else {
        log("the server did not stop cleanly; stopping");
        return Handover::Stop(1);
    };
    if stop_pending(signals).await {
        bound.close();
        return Handover::Stop(0);
    }
    // Before the exec: if the new process dies at once, the old version that comes back must not retry it.
    let applied = Releases::of(&candidate).filter(|(releases, build)| releases.current() != Some(*build));
    if let Some((releases, build)) = &applied {
        if let Err(error) = releases.mark(*build, Mark::Tried) {
            let server = Server::start(config, features, bound);
            return refuse(server, &format!("cannot mark build {build} as tried: {error}"));
        }
        // Also before the listener is made to survive an exec: the watcher must not hold it.
        if let Err(error) = crate::watcher::start(exe, &candidate) {
            log(&format!("nothing watches this update: {error}"));
        }
    }
    let variables = match bound.keep_across_exec() {
        Ok(variables) => variables,
        Err(error) => {
            let server = Server::start(config, features, bound);
            return refuse(server, &format!("the listener cannot be handed over: {error}"));
        }
    };
    log(&format!("exec {} serve", candidate.display()));
    {
        use std::io::Write as _;
        let _ignored = io::stdout().flush();
    }
    let error = Command::new(&candidate)
        .arg("serve")
        .envs(variables)
        // The builds render with the binary that runs them.
        .env("LG_RELEASE_BIN", &candidate)
        .exec();
    // Still here: the exec failed, and this process serves on.
    if let Some((releases, build)) = &applied {
        let _ignored = releases.mark(*build, Mark::Rejected);
    }
    bound.close_on_exec();
    let server = Server::start(config, features, bound);
    refuse(server, &format!("cannot exec {}: {error}", candidate.display()))
}

/// Whether a TERM or INT has arrived and not been acted on. A HUP that arrived meanwhile is dropped: the handover
/// is under way.
async fn stop_pending(signals: &mut web::Signals) -> bool {
    tokio::time::timeout(Duration::ZERO, signals.next())
        .await
        .is_ok_and(|signal| signal != "HUP")
}

async fn stop_now(jobs: &mut Jobs<'_>, server: Server) -> Handover {
    log("a stop signal came during the handover, stopping");
    jobs.stop().await;
    if let Some(bound) = server.finish().await {
        bound.close();
    }
    Handover::Stop(0)
}

/// The binary to hand over to: the one `reload.candidate` names (the file is used once), else this one. It must be
/// an executable file owned by the account that owns the state directory, and writable by no one else.
fn candidate(state: &Path) -> Result<PathBuf, String> {
    let named = state.join("reload.candidate");
    let path = match fs::read_to_string(&named) {
        Ok(text) => {
            let _ignored = fs::remove_file(&named);
            PathBuf::from(text.trim())
        }
        Err(_) => std::env::current_exe().map_err(|error| format!("cannot find this program: {error}"))?,
    };
    if !path.is_absolute() {
        return Err(format!("the candidate {} is not an absolute path", path.display()));
    }
    let meta = fs::metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let owner = fs::metadata(state)
        .map_err(|error| format!("{}: {error}", state.display()))?
        .uid();
    if !meta.is_file() || meta.mode() & 0o111 == 0 {
        return Err(format!("{} is not an executable file", path.display()));
    }
    if meta.uid() != owner || meta.mode() & 0o022 != 0 {
        return Err(format!(
            "{} must be this account's and writable by no one else",
            path.display()
        ));
    }
    Ok(path)
}

/// Runs `<candidate> selfcheck`, for up to [`SELFCHECK`]; on a failure, what it reported.
fn selfcheck(candidate: &Path) -> Result<(), String> {
    let mut child = Command::new(candidate)
        .arg("selfcheck")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("cannot run its selfcheck: {error}"))?;
    let deadline = Instant::now() + SELFCHECK;
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            stop_tree(child.id(), Some(&mut child), BUILD_GRACE);
            return Err(format!("its selfcheck took longer than {} s", SELFCHECK.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stdout);
    let failed: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("FAIL"))
        .map(|line| line.trim_start_matches("FAIL").trim())
        .collect();
    if failed.is_empty() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "its selfcheck failed ({})",
            error.lines().next().unwrap_or("no output")
        ));
    }
    Err(format!("its selfcheck failed: {}", failed.join("; ")))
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
pub(crate) fn replace(file: &Path, text: &str) {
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

/// Whether `pid` is this binary's `serve`, which hands over on HUP, and not the shell's (`LG_IMPL=sh`), which
/// stops: the shell's runs as `sh …/lookingglass serve`.
pub fn hands_over_on_hup(pid: &str) -> bool {
    args_of(pid).is_some_and(|args| {
        let program = args.split_whitespace().next().unwrap_or_default();
        let shell = Path::new(program)
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with("sh"));
        args.contains("lookingglass serve") && !shell
    })
}

/// Whether `pid` is `binary serve`.
pub fn runs(pid: &str, binary: &Path) -> bool {
    args_of(pid).is_some_and(|args| args.ends_with(&format!("{} serve", binary.display())))
}

/// The program `pid` runs, by its absolute path. `None` when it is gone or was started by another kind of path.
pub fn program(pid: &str) -> Option<PathBuf> {
    let args = args_of(pid)?;
    let (program, _) = args.rsplit_once(" serve")?;
    Some(PathBuf::from(program)).filter(|program| program.is_absolute())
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

    /// Starts nothing new and waits up to `within` for the running builds to end.
    async fn drain(&mut self, within: Duration) {
        let deadline = Instant::now() + within;
        loop {
            let mut running = false;
            for slot in &mut self.slots {
                if let Some(job) = slot.job.as_mut() {
                    if matches!(job.try_wait(), Ok(None)) {
                        running = true;
                    } else {
                        slot.job = None;
                    }
                }
            }
            self.record();
            if !running || Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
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
