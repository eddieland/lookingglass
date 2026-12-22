//! The service as the service manager sees it: a launchd job on macOS, a systemd user unit on Linux.
//!
//! A port of the reading half of `lib/service.sh`: `lg_service_kind`, the unit file and log paths, and
//! `lg_service_state`. Nothing here changes the service (`src/control.rs` does). The tools are the ones the shell
//! core calls, and the same test hooks replace them: `LG_SERVICE_KIND`, `LG_SERVICE_DIR`, `LG_LOG_DIR`,
//! `LG_LAUNCHCTL`, `LG_SYSTEMCTL` and `LG_JOURNALCTL`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Serialize;

/// The job's label under launchd.
pub const LABEL: &str = "dev.eddie.lookingglass";

/// The systemd unit's name.
pub const UNIT: &str = "lookingglass.service";

/// Which service manager runs the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// launchd, on macOS.
    Launchd,
    /// A systemd user unit, on Linux.
    Systemd,
    /// Neither: nothing restarts `lookingglass serve`.
    None,
}

/// What the service manager says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// Running, with this pid.
    Running,
    /// Known to the service manager and down, for example between restarts.
    NotRunning,
    /// The unit file is there and the service manager has not loaded it.
    NotLoaded,
    /// There is no unit file.
    NotInstalled,
    /// There is no service manager for this system.
    Unsupported,
}

impl State {
    /// The word `lg_service_state` prints.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NotRunning => "not-running",
            Self::NotLoaded => "not-loaded",
            Self::NotInstalled => "not-installed",
            Self::Unsupported => "unsupported",
        }
    }
}

/// The environment this module reads, gathered once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceEnv {
    /// `HOME`.
    pub home: Option<PathBuf>,
    /// `LG_SERVICE_KIND`: `launchd`, `systemd`, or an OS name; the running OS when unset.
    pub kind: Option<String>,
    /// `LG_SERVICE_DIR`: where the unit file is.
    pub service_dir: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`.
    pub xdg_config_home: Option<PathBuf>,
    /// `LG_LOG_DIR`: where launchd writes the log.
    pub log_dir: Option<PathBuf>,
    /// `LG_LAUNCHCTL`.
    pub launchctl: Option<OsString>,
    /// `LG_SYSTEMCTL`.
    pub systemctl: Option<OsString>,
    /// `LG_JOURNALCTL`.
    pub journalctl: Option<OsString>,
}

impl ServiceEnv {
    /// The values from this process's environment.
    pub fn from_process() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        Self {
            home: var("HOME").map(PathBuf::from),
            kind: var("LG_SERVICE_KIND").and_then(|v| v.into_string().ok()),
            service_dir: var("LG_SERVICE_DIR").map(PathBuf::from),
            xdg_config_home: var("XDG_CONFIG_HOME").map(PathBuf::from),
            log_dir: var("LG_LOG_DIR").map(PathBuf::from),
            launchctl: var("LG_LAUNCHCTL"),
            systemctl: var("LG_SYSTEMCTL"),
            journalctl: var("LG_JOURNALCTL"),
        }
    }

    /// The service manager.
    pub fn kind(&self) -> Kind {
        let os = match std::env::consts::OS {
            "macos" => "Darwin",
            "linux" => "Linux",
            other => other,
        };
        match self.kind.as_deref().unwrap_or(os) {
            "launchd" | "Darwin" => Kind::Launchd,
            "systemd" | "Linux" => Kind::Systemd,
            _ => Kind::None,
        }
    }

    fn home(&self) -> PathBuf {
        self.home.clone().unwrap_or_default()
    }

    /// The unit file: the `LaunchAgent`'s plist, or the systemd user unit.
    pub fn service_file(&self) -> PathBuf {
        let launchd = self.kind() == Kind::Launchd;
        let dir = self.service_dir.clone().unwrap_or_else(|| {
            if launchd {
                self.home().join("Library/LaunchAgents")
            } else {
                self.xdg_config_home
                    .clone()
                    .unwrap_or_else(|| self.home().join(".config"))
                    .join("systemd/user")
            }
        });
        if launchd {
            dir.join(format!("{LABEL}.plist"))
        } else {
            dir.join(UNIT)
        }
    }

    /// The log launchd writes.
    pub fn log_file(&self) -> PathBuf {
        self.log_dir
            .clone()
            .unwrap_or_else(|| self.home().join("Library/Logs/lookingglass"))
            .join("lookingglass.log")
    }

    /// The `launchctl` to run.
    pub fn launchctl(&self) -> OsString {
        self.launchctl.clone().unwrap_or_else(|| "launchctl".into())
    }

    /// The `systemctl` to run, which is always given `--user`.
    pub fn systemctl(&self) -> OsString {
        self.systemctl.clone().unwrap_or_else(|| "systemctl".into())
    }

    /// The `journalctl` to run.
    pub fn journalctl(&self) -> OsString {
        self.journalctl.clone().unwrap_or_else(|| "journalctl".into())
    }

    /// The service's state and, when it runs, its pid: `lg_service_state`.
    pub fn state(&self) -> (State, Option<u32>) {
        match self.kind() {
            Kind::Launchd => self.launchd_state(),
            Kind::Systemd => self.systemd_state(),
            Kind::None => (State::Unsupported, None),
        }
    }

    fn launchd_state(&self) -> (State, Option<u32>) {
        let user = output(&self.launchctl(), &["print", &format!("gui/{}/{LABEL}", uid())]);
        let printed = user.or_else(|| output(&self.launchctl(), &["print", &format!("system/{LABEL}")]));
        let Some(printed) = printed else {
            let state = if self.service_file().is_file() {
                State::NotLoaded
            } else {
                State::NotInstalled
            };
            return (state, None);
        };
        // The first `state = …` and `pid = …`, as the shell's awk takes them.
        let field = |name: &str| {
            printed.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next() == Some(name) && words.next().is_some())
                    .then(|| words.next().map(str::to_owned))
                    .flatten()
            })
        };
        match (field("state").as_deref(), field("pid").and_then(|p| p.parse().ok())) {
            (Some("running"), Some(pid)) => (State::Running, Some(pid)),
            _ => (State::NotRunning, None),
        }
    }

    fn systemd_state(&self) -> (State, Option<u32>) {
        if !self.service_file().is_file() {
            return (State::NotInstalled, None);
        }
        let active = output_any(&self.systemctl(), &["--user", "is-active", UNIT]).unwrap_or_default();
        match active.trim() {
            "active" => {
                let pid = output_any(&self.systemctl(), &["--user", "show", "-p", "MainPID", UNIT])
                    .and_then(|out| {
                        out.lines()
                            .find_map(|line| line.strip_prefix("MainPID="))
                            .and_then(|pid| pid.trim().parse::<u32>().ok())
                    })
                    .filter(|pid| *pid != 0);
                (State::Running, pid)
            }
            "activating" | "deactivating" | "failed" => (State::NotRunning, None),
            _ => (State::NotLoaded, None),
        }
    }
}

/// The standard output of a command that succeeded, or `None`.
fn output(program: &OsString, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stderr(Stdio::null()).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The standard output of a command, whatever its exit status: `systemctl is-active` exits non-zero for a unit
/// that is not active and still says what it is.
fn output_any(program: &OsString, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).stderr(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// This process's user id, from `id -u` as the shell core gets it.
pub(crate) fn uid() -> String {
    output(&"id".into(), &["-u"]).map_or_default(|out| out.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_follows_lg_service_kind() {
        for (value, want) in [
            ("launchd", Kind::Launchd),
            ("Darwin", Kind::Launchd),
            ("systemd", Kind::Systemd),
            ("Linux", Kind::Systemd),
            ("FreeBSD", Kind::None),
        ] {
            let env = ServiceEnv {
                kind: Some(value.to_owned()),
                ..ServiceEnv::default()
            };
            assert_eq!(env.kind(), want, "{value}");
        }
    }

    #[test]
    fn paths_follow_the_shell_core() {
        let launchd = ServiceEnv {
            home: Some("/h".into()),
            kind: Some("launchd".to_owned()),
            ..ServiceEnv::default()
        };
        assert_eq!(
            launchd.service_file(),
            PathBuf::from("/h/Library/LaunchAgents/dev.eddie.lookingglass.plist"),
            "the LaunchAgent"
        );
        assert_eq!(
            launchd.log_file(),
            PathBuf::from("/h/Library/Logs/lookingglass/lookingglass.log"),
            "the log"
        );
        let systemd = ServiceEnv {
            kind: Some("systemd".to_owned()),
            xdg_config_home: Some("/x".into()),
            ..launchd
        };
        assert_eq!(
            systemd.service_file(),
            PathBuf::from("/x/systemd/user/lookingglass.service"),
            "the user unit"
        );
    }

    #[test]
    fn no_service_manager_is_unsupported_without_running_anything() {
        let env = ServiceEnv {
            kind: Some("Plan9".to_owned()),
            launchctl: Some("/nonexistent".into()),
            ..ServiceEnv::default()
        };
        assert_eq!(env.state(), (State::Unsupported, None), "unsupported");
    }
}
