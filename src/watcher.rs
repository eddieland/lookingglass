//! The watch over an update: a release that freezes cannot say so itself.
//!
//! A handover replaces the old version's process, so nothing is left of it to notice that the new one hangs. The new
//! one probes itself, which a frozen process never gets to. So just before the exec the old version starts its own
//! binary as `debug watch-update`, detached from the service. It asks the live address for a page until the release
//! has become `current`. If nothing answers for 45 seconds, it marks the release rejected and kills the service; the
//! service manager then starts the release before it.
//!
//! It is the old version's code, so a fault in the new one cannot be in its watcher. It ends by itself: when the
//! release is current, when the service runs anything else, or after ten minutes.

use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::build::log;
use crate::config::Config;
use crate::releases::{Mark, Releases};
use crate::web::Listen;

/// How long the service may go without answering. Longer than the new version's own probe takes to give up, so that
/// one gets to say what failed.
const PATIENCE: Duration = Duration::from_secs(45);

/// How often it asks.
const EVERY: Duration = Duration::from_secs(3);

/// How long the exec may take to happen once the watch has begun.
const EXEC: Duration = Duration::from_secs(15);

/// The longest a watch lasts, whatever happens.
const LONGEST: Duration = Duration::from_secs(600);

/// Starts the watch over `candidate`, which is about to replace this process: `exe debug watch-update`, as a process
/// that belongs to nobody here, so that the new version neither inherits nor has to reap it.
///
/// # Errors
///
/// If it cannot be started.
pub fn start(exe: &Path, candidate: &Path) -> std::io::Result<()> {
    // The shell puts it in the background and ends, which hands it to init.
    let started = Command::new("/bin/sh")
        .args(["-c", "\"$@\" &", "sh"])
        .arg(exe)
        .args(["debug", "watch-update", &std::process::id().to_string()])
        .arg(candidate)
        .env("LG_LOG_TS", "1")
        .stdin(Stdio::null())
        // Its own group: launchd stops what is left of the service's when the service dies.
        .process_group(0)
        .status()?;
    if started.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("the shell could not start it"))
    }
}

/// `lookingglass debug watch-update PID BINARY`: watches the service `pid` while it runs `binary`.
pub fn run(config: &Config, pid: &str, binary: &Path) -> u8 {
    let Some((releases, build)) = Releases::of(binary) else {
        log("watch-update: that binary is not an applied release");
        return 1;
    };
    let (Ok(listen), Ok(runtime)) = (
        Listen::from_config(config),
        tokio::runtime::Builder::new_current_thread().enable_all().build(),
    ) else {
        log("watch-update: cannot start");
        return 1;
    };
    let patience = std::env::var("LG_WATCH_PATIENCE")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .map_or(PATIENCE, Duration::from_secs);
    let runs_it = || crate::serve::runs(pid, binary);

    let began = Instant::now();
    while !runs_it() {
        if began.elapsed() > EXEC {
            // Refused after all, or stopped.
            return 0;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // `Instant` stands still while the machine sleeps, so a nap is not taken for a freeze.
    let mut answered = Instant::now();
    let mut missed = 0_u32;
    while began.elapsed() < LONGEST && releases.current() != Some(build) {
        if runtime.block_on(crate::probe::answers(&listen, config)) {
            answered = Instant::now();
            missed = 0;
        } else {
            missed += 1;
        }
        // Asked again just before anything is done: it may have been stopped, or have given up by itself.
        if !runs_it() {
            return 0;
        }
        if missed >= 3 && answered.elapsed() >= patience {
            log(&format!(
                "build {build} has not answered for {} s: stopping it, so that the release before it starts",
                answered.elapsed().as_secs()
            ));
            let _ignored = releases.mark(build, Mark::Rejected);
            // KILL: a frozen process does not act on TERM, and one that did would count as stopped on purpose.
            let _ignored = crate::process::run("kill", &["-s", "KILL", pid]);
            return 0;
        }
        std::thread::sleep(EVERY.min(patience / 4));
    }
    0
}
