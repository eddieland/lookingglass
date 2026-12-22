//! `lookingglass install` and `uninstall`: ports of `lib/install.sh`.
//!
//! Both can be repeated and neither uses sudo: whatever needs root is printed as a manual step, and the install goes
//! on to `doctor` so the gap is visible.
//!
//! The binary is already here when this runs: the shim fetched the pinned release to run it. What it installs is the
//! config, the pinned Node, a first build, the service and the tailscale handler.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::build::log;
use crate::config::{self, Config, Places};
use crate::control::Control;
use crate::doctor::{self, DoctorEnv};
use crate::handler::{Handler, Setup};
use crate::process::find_in_path;
use crate::service::Kind;

/// How the steps that fetch and build are run: by [`crate::cli`], or by a stand-in in the tests.
pub trait Steps {
    /// Has the pinned Node, or says why not.
    ///
    /// # Errors
    ///
    /// With the reason.
    fn tools(&self, out: &mut dyn Write) -> Result<(), String>;
    /// Builds everything once. Says whether all of it succeeded.
    fn build(&self, out: &mut dyn Write) -> bool;
    /// Runs `doctor`. Says whether nothing failed.
    fn doctor(&self, out: &mut dyn Write) -> bool;
}

fn step(out: &mut dyn Write, title: &str) {
    let _ignored = writeln!(out, "\n== {title}");
    let _ignored = out.flush();
}

/// Checked before anything is fetched, so a bare box gets one complete list and not one error per run.
fn prerequisites(control: &Control<'_>) -> bool {
    let path = std::env::var_os("PATH");
    let has = |tool: &str| find_in_path(tool, path.as_deref()).is_some();
    let mut missing: Vec<&str> = ["curl", "tar", "git"].into_iter().filter(|tool| !has(tool)).collect();
    let checksums = has("shasum") || (has("sha256sum") && has("sha512sum"));
    if !checksums {
        missing.push("shasum");
    }
    if !missing.is_empty() {
        log(&format!("missing prerequisites: {}", missing.join(" ")));
        log(if cfg!(target_os = "macos") {
            "on macOS they come with the Command Line Tools: xcode-select --install"
        } else {
            "install them with the system package manager (for example: apt install curl tar git coreutils)"
        });
        return false;
    }
    if control.service.kind() == Kind::None {
        log("this system is not supported: the service needs launchd (macOS) or systemd (Linux)");
        return false;
    }
    true
}

/// Whether there is a config. A missing one is created from the example, and needs `ALLOWED_LOGINS` before anything
/// can run.
fn have_config(places: &Places) -> bool {
    let conf = places.conf_path();
    if conf.is_file() {
        return true;
    }
    match create_config(&places.root().join("lookingglass.conf.example"), &conf) {
        Ok(()) => {
            log(&format!("created {} from the example.", conf.display()));
            log("Set ALLOWED_LOGINS in it to your Tailscale login, exactly as the admin console shows it");
            log("(there is no default for who gets in), then run ./install.sh again.");
        }
        Err(error) => log(&format!("cannot create {}: {error}", conf.display())),
    }
    false
}

fn create_config(example: &Path, conf: &PathBuf) -> io::Result<()> {
    let text = fs::read(example)?;
    // 0600 from the first byte: a later auth backend may keep a secret in this file.
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(conf)?
        .write_all(&text)
}

/// How long to wait for the backend: 60 s, or `LG_INSTALL_WAIT` for the tests.
fn patience() -> u64 {
    std::env::var("LG_INSTALL_WAIT")
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(60)
}

/// Waits until the backend answers HTTP at all: with no login the right answer is a 403.
fn wait(config: &Config, seconds: u64) -> bool {
    for _ in 0..seconds {
        if doctor::backend_answers(config) {
            return true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    doctor::backend_answers(config)
}

/// `lookingglass install`. Says whether everything is in place.
pub fn install(
    places: &Places,
    env: &DoctorEnv,
    control: &Control<'_>,
    steps: &dyn Steps,
    out: &mut dyn Write,
) -> bool {
    step(out, "prerequisites");
    if !prerequisites(control) {
        return false;
    }
    let _ignored = writeln!(out, "curl, tar, git and a checksum tool are present");

    step(out, "config");
    if !have_config(places) {
        return false;
    }
    let config = match config::load(places) {
        Ok(config) => config,
        Err(error) => {
            log(&error.to_string());
            return false;
        }
    };
    let _ignored = writeln!(out, "using {}", places.conf_path().display());
    let vault = config.get("VAULT_PATH").unwrap_or_default();
    if !Path::new(vault).is_dir() {
        log(&format!(
            "warning: VAULT_PATH {vault} does not exist yet: the notes build will fail"
        ));
    }

    step(out, "tools (pinned, checksums verified)");
    if let Err(message) = steps.tools(out) {
        log(&message);
        return false;
    }

    let mut whole = true;
    step(out, "first build");
    // A failing feature must not end the install: the portal serves what did build, and /status and doctor show the
    // rest.
    if !steps.build(out) {
        log(&format!(
            "warning: a build failed; carrying on (logs are in {}/build/)",
            config.state().display()
        ));
        whole = false;
    }

    step(out, "service");
    let seconds = patience();
    if control.install().is_err() {
        log("warning: the service was not installed");
        whole = false;
    } else {
        let _ignored = writeln!(out, "installed {}", control.service.service_file().display());
        if wait(&config, seconds) {
            let _ignored = writeln!(out, "the backend answers");
        } else {
            log(&format!(
                "warning: the backend did not answer within {seconds} s (see ./lookingglass logs)"
            ));
            whole = false;
        }
    }

    step(out, "tailscale serve");
    let handler = Handler {
        config: &config,
        env,
        control,
    };
    match handler.setup(out) {
        Setup::Done { moved: true } => {
            // The restart removes the old listener first: give that a moment before asking the new one.
            std::thread::sleep(Duration::from_secs(2));
            if !wait(&config, seconds) {
                log("warning: the backend did not come back on the new transport (see ./lookingglass logs)");
            }
        }
        Setup::Done { moved: false } => {}
        Setup::Failed | Setup::Denied | Setup::Foreign => whole = false,
    }

    step(out, "doctor");
    whole &= steps.doctor(out);
    let _ignored = writeln!(
        out,
        "{}",
        if whole {
            "lookingglass is installed."
        } else {
            "lookingglass is NOT fully installed: see the warnings and FAIL lines above."
        }
    );
    whole
}

/// `lookingglass uninstall`: removes the service and our tailscale handler. The checkout, the config, the state and
/// the logs stay. Says whether both are gone.
///
/// A broken or missing config does not keep the service installed. The handler is only looked for with the config's
/// own port and socket, never with guessed defaults.
pub fn uninstall(places: &Places, env: &DoctorEnv, control: &Control<'_>, out: &mut dyn Write) -> bool {
    let conf = places.conf_path();
    let config = config::load(places).ok();
    let mut gone = config.as_ref().is_some_and(|config| {
        let handler = Handler { config, env, control };
        handler.remove(out)
    });
    if config.is_none() {
        log(&format!(
            "the config at {} cannot be read, so the tailscale serve handler was not checked:",
            conf.display()
        ));
        log(concat!(
            "fix the config and run uninstall again, or remove it with ",
            "'tailscale serve --https=<port> --set-path=/ off'"
        ));
    }
    if control.remove().is_ok() {
        let _ignored = writeln!(out, "service: removed {}", control.service.service_file().display());
    } else {
        gone = false;
    }
    let _ignored = writeln!(
        out,
        "kept: {}, {}, {} and the logs. Delete them yourself if you want them gone.",
        places.root().display(),
        conf.display(),
        places.state_path().display()
    );
    gone
}
