//! Changing the service: writing its unit file, and starting, stopping and removing it.
//!
//! A port of the other half of `lib/service.sh` (`src/service.rs` has the reading half). It is a `LaunchAgent` on
//! macOS and a systemd user unit on Linux; both run `<checkout>/lookingglass serve` and restart it when it exits.
//! Nothing here needs root. A `LaunchDaemon` (service/README.md) is seen, reported and never fought with.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::build::log;
use crate::doctor::{self, DoctorEnv};
use crate::process;
use crate::service::{Kind, LABEL, ServiceEnv, State, UNIT, uid};

/// The unit files, with `@REPO@`, `@HOME@`, `@LOGDIR@` and `@USER@` to fill in.
const AGENT: &str = include_str!("../service/dev.eddie.lookingglass.plist.in");
const DAEMON: &str = include_str!("../service/dev.eddie.lookingglass.daemon.plist.in");
const SYSTEMD: &str = include_str!("../service/lookingglass.service.in");

/// Above this many bytes the log launchd writes is moved aside before the job starts.
const LOG_MAX: u64 = 5 * 1024 * 1024;

/// Which unit file to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Template {
    /// The `LaunchAgent`.
    Launchd,
    /// The systemd user unit.
    Systemd,
    /// The `LaunchDaemon`, which only service/README.md uses.
    Daemon,
}

/// The service of the checkout at `root`.
#[derive(Debug)]
pub struct Control<'a> {
    /// The service manager and its paths.
    pub service: &'a ServiceEnv,
    /// The checkout: its `lookingglass` is what the unit runs.
    pub root: &'a Path,
    /// `loginctl` and the lingering directory.
    pub env: &'a DoctorEnv,
}

/// The step was refused or failed, and the reason is logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

type Done = Result<(), Failed>;

/// Logs `message` and fails.
fn fail<T>(message: &str) -> Result<T, Failed> {
    log(message);
    Err(Failed)
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Control<'_> {
    // ---- the unit file -------------------------------------------------------------------------------------------

    /// The unit file's text for this checkout and account.
    ///
    /// # Errors
    ///
    /// For a path the file cannot hold: a newline anywhere, or a quote, backslash or dollar sign under systemd.
    pub fn render(&self, template: Template) -> Result<String, Failed> {
        let repo = self.root.display().to_string();
        let home = self.service.home.clone().unwrap_or_default().display().to_string();
        let logs = self.log_dir().display().to_string();
        let user = process::user_name();
        if [&repo, &home, &logs].iter().any(|path| path.contains('\n')) {
            return fail("cannot write a service file for a path with a newline in it");
        }
        let (text, repo) = match template {
            Template::Systemd => {
                // systemd expands $ and \ and ends the word at " in ExecStart: not worth the quoting rules.
                if repo.contains(['"', '\\', '$']) {
                    return fail(&format!(
                        "cannot write a systemd unit for a checkout path containing \" \\ or $: move {repo}"
                    ));
                }
                return Ok(fill(SYSTEMD, [&repo.replace('%', "%%"), &home, &logs, &user]));
            }
            Template::Launchd => (AGENT, repo),
            Template::Daemon => (DAEMON, repo),
        };
        Ok(fill(text, [&xml(&repo), &xml(&home), &xml(&logs), &xml(&user)]))
    }

    fn log_dir(&self) -> PathBuf {
        self.service
            .log_file()
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf)
    }

    fn unsupported<T>(&self) -> Result<T, Failed> {
        fail(&format!(
            "no service manager for {}: run '{}/lookingglass serve' under a supervisor of your own",
            process::uname("-s"),
            self.root.display()
        ))
    }

    // ---- launchd -------------------------------------------------------------------------------------------------

    fn launchctl(&self, args: &[&str]) -> bool {
        quiet(Command::new(self.service.launchctl()).args(args))
    }

    /// `print` is the only reliable test: bootstrap answers 5 both for "already loaded" and for "disabled".
    fn loaded(&self) -> bool {
        self.launchctl(&["print", &target()])
    }

    /// Whether the manual `LaunchDaemon` is loaded. Reading the system domain needs no root.
    fn daemon(&self) -> bool {
        self.launchctl(&["print", &format!("system/{LABEL}")])
    }

    /// Waits until the job is loaded, or is not; gives up after `seconds`.
    fn wait_loaded(&self, want: bool, seconds: u64) -> bool {
        for _ in 0..seconds {
            if self.loaded() == want {
                return true;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        self.loaded() == want
    }

    /// launchd never rotates the log and holds it open while the job is loaded, so the one safe moment to move it
    /// aside is just before a bootstrap.
    fn rotate_log(&self) {
        let file = self.service.log_file();
        if fs::metadata(&file).is_ok_and(|meta| meta.len() > LOG_MAX) {
            let mut aside = file.clone().into_os_string();
            aside.push(".1");
            let _ignored = fs::rename(&file, aside);
        }
    }

    fn bootstrap(&self) -> Done {
        if !self.launchctl(&["print", &domain()]) {
            log(&format!(
                "no GUI login session for {}, so a LaunchAgent cannot run: log in at the console (or enable",
                process::user_name()
            ));
            return fail("automatic login), or install the LaunchDaemon variant by hand: see service/README.md");
        }
        make_dir(&self.log_dir())?;
        self.rotate_log();
        // A label left disabled by an earlier `launchctl disable` would make bootstrap fail.
        let _ignored = self.launchctl(&["enable", &target()]);
        let file = self.service.service_file();
        let said = Command::new(self.service.launchctl())
            .args(["bootstrap", &domain()])
            .arg(&file)
            .output()
            .map_or_default(|output| String::from_utf8_lossy(&output.stderr).trim().to_owned());
        if self.wait_loaded(true, 10) {
            return Ok(());
        }
        let said = if said.is_empty() { said } else { format!(": {said}") };
        fail(&format!("launchd did not load {}{said}", file.display()))
    }

    fn bootout(&self) -> Done {
        if !self.loaded() {
            return Ok(());
        }
        let _ignored = self.launchctl(&["bootout", &target()]);
        // ExitTimeOut is 20 s: serve may take that long to stop a running build.
        if self.wait_loaded(false, 25) {
            return Ok(());
        }
        fail(&format!("launchd still has {LABEL} loaded after 25 s"))
    }

    // ---- systemd -------------------------------------------------------------------------------------------------

    fn systemctl(&self, args: &[&str]) -> bool {
        quiet(Command::new(self.service.systemctl()).arg("--user").args(args))
    }

    /// The user manager is only reachable with a session bus (not from su, cron or some containers).
    fn reachable(&self) -> Done {
        if Command::new(self.service.systemctl())
            .arg("--version")
            .output()
            .is_err()
        {
            return fail(&format!(
                "systemctl not found: run '{}/lookingglass serve' under a supervisor of your own",
                self.root.display()
            ));
        }
        if self.systemctl(&["show-environment"]) {
            return Ok(());
        }
        log(&format!(
            "cannot reach the systemd user manager (no session bus). Log in as {} over SSH or at the console,",
            process::user_name()
        ));
        fail(&format!(
            "or export XDG_RUNTIME_DIR=/run/user/{}, then run this again",
            uid()
        ))
    }

    /// Without lingering the unit stops at the last logout and does not start at boot. Whether an account may switch
    /// it on for itself is up to polkit: try, check again, and otherwise print the one manual step.
    fn ensure_linger(&self) {
        let user = process::user_name();
        if doctor::lingering(self.env) == Some(true) {
            return;
        }
        let _ignored = process::within(
            Command::new(doctor::loginctl(self.env)).args(["enable-linger", &user]),
            Some(Duration::from_secs(15)),
        );
        if doctor::lingering(self.env) == Some(true) {
            log(&format!("lingering enabled for {user}: the service starts at boot"));
            return;
        }
        log(&format!(
            "lingering is off, so the service stops when {user} logs out and does not start at boot."
        ));
        log(&format!(
            "Manual step (needs root):  sudo loginctl enable-linger {user}"
        ));
    }

    // ---- install and remove --------------------------------------------------------------------------------------

    /// Writes the unit file and starts the service, or restarts it. Safe to repeat.
    ///
    /// # Errors
    ///
    /// If the file cannot be written or the service manager does not take it.
    pub fn install(&self) -> Done {
        let template = match self.service.kind() {
            Kind::Launchd => Template::Launchd,
            Kind::Systemd => Template::Systemd,
            Kind::None => return self.unsupported(),
        };
        let file = self.service.service_file();
        if let Some(dir) = file.parent() {
            make_dir(dir)?;
        }
        let text = self.render(template)?;
        let changed = fs::read_to_string(&file).ok().as_deref() != Some(text.as_str());
        if changed {
            write_whole(&file, &text).or_else(|error| fail(&format!("cannot write {}: {error}", file.display())))?;
        }
        if template == Template::Systemd {
            self.reachable()?;
            if !self.systemctl(&["daemon-reload"]) {
                return fail("systemctl --user daemon-reload failed");
            }
            for verb in ["enable", "restart"] {
                if !self.systemctl(&[verb, UNIT]) {
                    return fail(&format!("systemctl --user {verb} {UNIT} failed"));
                }
            }
            self.ensure_linger();
            return Ok(());
        }
        if self.daemon() {
            // Two copies would fight over the socket. The daemon is root's to restart.
            let _ignored = fs::remove_file(&file);
            log("the LaunchDaemon variant is loaded, so no LaunchAgent was installed. To restart it:");
            log(&format!("  sudo launchctl kickstart -k system/{LABEL}"));
            return Ok(());
        }
        if !self.loaded() {
            return self.bootstrap();
        }
        if changed {
            // launchd keeps the definition it loaded: a changed plist needs a reload, not a restart.
            self.bootout()?;
            return self.bootstrap();
        }
        let _ignored = self.launchctl(&["kickstart", "-k", &target()]);
        Ok(())
    }

    /// Stops the service and deletes the unit file. Logs, state and the checkout stay.
    ///
    /// # Errors
    ///
    /// If it does not stop, or is the `LaunchDaemon`, which only root can remove.
    pub fn remove(&self) -> Done {
        let file = self.service.service_file();
        match self.service.kind() {
            Kind::Launchd => {
                self.bootout()?;
                let _ignored = fs::remove_file(&file);
                if self.daemon() {
                    log("the LaunchDaemon variant is still loaded; removing it needs root:");
                    log(&format!("  sudo launchctl bootout system/{LABEL}"));
                    return fail(&format!("  sudo rm /Library/LaunchDaemons/{LABEL}.plist"));
                }
            }
            Kind::Systemd => {
                if file.is_file() && self.reachable().is_ok() {
                    let _ignored = self.systemctl(&["disable", "--now", UNIT]);
                }
                let _ignored = fs::remove_file(&file);
                let _ignored = self.systemctl(&["daemon-reload"]);
            }
            Kind::None => return self.unsupported(),
        }
        Ok(())
    }

    /// Restarts the service if the service manager has it, for a transport that changed under it; nothing to do when
    /// it is not loaded.
    ///
    /// # Errors
    ///
    /// Under the `LaunchDaemon`, which only root can restart: the manual step is logged.
    pub fn restart_if_up(&self) -> Done {
        let restarted = match self.service.kind() {
            Kind::Launchd if self.loaded() => self.launchctl(&["kickstart", "-k", &target()]),
            Kind::Launchd if self.daemon() => {
                log("the LaunchDaemon variant is loaded and only root can restart it:");
                return fail(&format!("  sudo launchctl kickstart -k system/{LABEL}"));
            }
            Kind::Systemd if self.service.service_file().is_file() && self.systemctl(&["is-active", UNIT]) => {
                self.systemctl(&["restart", UNIT])
            }
            _ => true,
        };
        if restarted { Ok(()) } else { Err(Failed) }
    }

    // ---- the commands --------------------------------------------------------------------------------------------

    fn need_file(&self) -> Done {
        match self.service.kind() {
            Kind::None => return self.unsupported(),
            Kind::Launchd if self.daemon() => {
                return fail("the service runs as a LaunchDaemon, which only root controls: see service/README.md");
            }
            _ => {}
        }
        let file = self.service.service_file();
        if file.is_file() {
            return Ok(());
        }
        fail(&format!(
            "the service is not installed (no {}): run ./lookingglass install",
            file.display()
        ))
    }

    fn say_state(&self, out: &mut dyn Write) {
        let line = match self.service.state() {
            (State::Running, pid) => {
                let pid = pid.map_or_else(|| "-".to_owned(), |pid| pid.to_string());
                format!("running (pid {pid})")
            }
            (state, _) => state.word().to_owned(),
        };
        let _ignored = writeln!(out, "lookingglass: {line}");
    }

    /// `lookingglass start`.
    ///
    /// # Errors
    ///
    /// If the service is not installed, is root's, or does not start.
    pub fn start(&self, out: &mut dyn Write) -> Done {
        self.need_file()?;
        if self.service.kind() == Kind::Systemd {
            self.reachable()?;
            if !self.systemctl(&["start", UNIT]) {
                return fail(&format!("systemctl --user start {UNIT} failed"));
            }
        } else if self.loaded() {
            // A no-op when it runs, and it skips the restart throttle when it does not.
            let _ignored = self.launchctl(&["kickstart", &target()]);
        } else {
            self.bootstrap()?;
        }
        self.say_state(out);
        Ok(())
    }

    /// `lookingglass stop`.
    ///
    /// # Errors
    ///
    /// If the service is not installed, is root's, or does not stop.
    pub fn stop(&self, out: &mut dyn Write) -> Done {
        self.need_file()?;
        let again = if self.service.kind() == Kind::Systemd {
            self.reachable()?;
            if !self.systemctl(&["stop", UNIT]) {
                return fail(&format!("systemctl --user stop {UNIT} failed"));
            }
            "it starts again at the next boot or login"
        } else {
            // KeepAlive would bring it straight back after a kill, so stop means unload.
            self.bootout()?;
            "launchd loads it again at the next login"
        };
        let _ignored = writeln!(out, "lookingglass: stopped ({again}; 'uninstall' removes it)");
        Ok(())
    }

    /// `lookingglass restart`. The caller has checked that the config and the features load: `serve` refuses to start
    /// on ones that do not, and a restart would then take a healthy portal down.
    ///
    /// # Errors
    ///
    /// If the service is not installed, is root's, or does not restart.
    pub fn restart(&self, features: Result<(), String>, out: &mut dyn Write) -> Done {
        self.need_file()?;
        if let Err(message) = features {
            log(&message);
            return fail("a feature manifest is invalid, so the running service was left alone");
        }
        if self.service.kind() == Kind::Systemd {
            self.reachable()?;
            if !self.systemctl(&["restart", UNIT]) {
                return fail(&format!("systemctl --user restart {UNIT} failed"));
            }
        } else if !self.loaded() {
            self.bootstrap()?;
        } else if !self.launchctl(&["kickstart", "-k", &target()]) {
            return fail("launchctl kickstart failed");
        }
        self.say_state(out);
        Ok(())
    }
}

/// Fills a unit file in, in one pass, so a path that holds a token's text is left as it is.
fn fill(template: &str, [repo, home, logs, user]: [&str; 4]) -> String {
    let tokens = [("@REPO@", repo), ("@HOME@", home), ("@LOGDIR@", logs), ("@USER@", user)];
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('@') {
        let (before, from) = rest.split_at(at);
        filled.push_str(before);
        if let Some((token, value)) = tokens.iter().find(|(token, _)| from.starts_with(token)) {
            filled.push_str(value);
            rest = from.strip_prefix(token).unwrap_or_default();
        } else {
            filled.push('@');
            rest = from.strip_prefix('@').unwrap_or_default();
        }
    }
    filled.push_str(rest);
    filled
}

fn domain() -> String {
    format!("gui/{}", uid())
}

fn target() -> String {
    format!("gui/{}/{LABEL}", uid())
}

/// Runs a command to the end with its output dropped, and says whether it succeeded.
fn quiet(command: &mut Command) -> bool {
    process::within(command, None).is_some_and(|ran| ran.success)
}

fn make_dir(dir: &Path) -> Done {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .or_else(|error| fail(&format!("cannot create {}: {error}", dir.display())))
}

/// Writes a file beside its place and renames it there.
fn write_whole(file: &Path, text: &str) -> io::Result<()> {
    let mut temporary = file.to_path_buf().into_os_string();
    temporary.push(format!(".tmp.{}", std::process::id()));
    fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_looks_like_a_token_is_not_filled_in_again() {
        let filled = fill("<@REPO@> <@USER@> a@b @X@", ["/x/@USER@", "", "", "me"]);
        assert_eq!(filled, "</x/@USER@> <me> a@b @X@");
    }
}
