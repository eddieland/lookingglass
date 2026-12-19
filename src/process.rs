//! Running the tools lookingglass asks: with standard input closed, standard error dropped and, where the shell
//! core used `lg_timeout`, a time limit.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// What a finished command printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// Whether it exited 0.
    pub success: bool,
    /// Its standard output.
    pub stdout: String,
}

impl Ran {
    /// The output as a shell's `$(…)` gives it: without the trailing newlines.
    pub fn text(&self) -> &str {
        self.stdout.trim_end_matches('\n')
    }

    /// The output of a command that succeeded, else nothing: `x=$(cmd) || x=''`.
    pub fn text_if_ok(&self) -> &str {
        if self.success { self.text() } else { "" }
    }
}

/// Runs `program args…` to the end. `None` when it cannot be started.
pub fn run<S: AsRef<OsStr>>(program: impl AsRef<OsStr>, args: &[S]) -> Option<Ran> {
    within(Command::new(program).args(args), None)
}

/// Runs a command, killing it after `limit` (a run cut short has `success` false and keeps what it printed).
/// `None` when it cannot be started.
pub fn within(command: &mut Command, limit: Option<Duration>) -> Option<Ran> {
    if limit.is_some() {
        // Its own process group, so the time limit stops whatever it started too, as `lg_timeout` does: a
        // grandchild left running would hold the output pipe open.
        std::os::unix::process::CommandExt::process_group(command, 0);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        drop(stdout.read_to_end(&mut bytes));
        bytes
    });
    let success = wait(&mut child, limit);
    let bytes = reader.join().unwrap_or_default();
    Some(Ran {
        success,
        stdout: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

fn wait(child: &mut Child, limit: Option<Duration>) -> bool {
    let Some(limit) = limit else {
        return child.wait().is_ok_and(|status| status.success());
    };
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let group = format!("-{}", child.id());
                drop(run("kill", &["-s", "KILL", "--", &group]));
                drop(child.kill());
                drop(child.wait());
                return false;
            }
        }
    }
}

/// Whether `path` is something `[ -x ]` accepts: it exists and has an execute bit.
pub fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

/// `command -v name` over `path` (a `PATH` value): the first executable file, spelled as found.
pub fn find_in_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?).find_map(|dir| {
        let dir = if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir
        };
        let candidate = dir.join(name);
        (candidate.is_file() && executable(&candidate)).then_some(candidate)
    })
}

/// The user's login name, as `id -un` says it.
pub fn user_name() -> String {
    run("id", &["-un"]).map_or_default(|ran| ran.text().to_owned())
}

/// `uname -s` or `uname -m`.
pub fn uname(flag: &str) -> String {
    run("uname", &[flag]).map_or_default(|ran| ran.text().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_runs_and_its_output_is_kept() {
        let ran = run("sh", &["-c", "printf 'a\\n\\n'; exit 3"]).expect("sh runs");
        assert!(!ran.success, "exit 3");
        assert_eq!(ran.text(), "a", "trailing newlines go");
        assert_eq!(ran.text_if_ok(), "", "a failed command gives nothing");
    }

    #[test]
    fn the_time_limit_stops_a_command() {
        let started = Instant::now();
        let ran = within(
            Command::new("sh").args(["-c", "echo early; sleep 30"]),
            Some(Duration::from_millis(300)),
        )
        .expect("sh runs");
        assert!(started.elapsed() < Duration::from_secs(10), "killed early");
        assert!(!ran.success, "a killed command did not succeed");
        assert_eq!(ran.text(), "early", "what it printed is kept");
    }

    #[test]
    fn a_missing_command_is_none() {
        assert_eq!(run("/nonexistent/tool", &["x"]), None, "cannot start");
    }

    #[test]
    fn path_lookup_takes_the_first_executable() {
        let dir = tempfile::tempdir().expect("a directory");
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for d in [&a, &b] {
            std::fs::create_dir(d).expect("made");
        }
        std::fs::write(a.join("tool"), "").expect("written");
        std::fs::write(b.join("tool"), "#!/bin/sh\n").expect("written");
        assert!(
            run("chmod", &["755", &b.join("tool").display().to_string()]).is_some(),
            "chmod runs"
        );
        let path = std::env::join_paths([&a, &b]).expect("joined");
        assert_eq!(
            find_in_path("tool", Some(&path)),
            Some(b.join("tool")),
            "a is not executable"
        );
        assert_eq!(find_in_path("none", Some(&path)), None, "absent");
    }
}
