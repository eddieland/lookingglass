//! `lookingglass status` and `lookingglass logs`: ports of `lg_cmd_status` and `lg_cmd_logs` in `lib/service.sh`.
//!
//! Plain output is byte for byte the shell's, so the shell's tests read either. `status --json` prints the same
//! facts as one document: fixed words, timestamps and counts, with no path, URL or error text (design/rust.md, "The
//! service and frontend seam").

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use clap::builder::styling::{AnsiColor, Color, Style};
use serde::Serialize;

use crate::color::paint;
use crate::config::Config;
use crate::feature::Feature;
use crate::service::{Kind, ServiceEnv, State};

/// How Caddy listens, as `lg_listen_mode` decides: `LISTEN` unless it is `auto`, then the installer's choice in
/// `$LG_STATE/listen`, and the unix socket by default.
pub fn listen_mode(config: &Config) -> &'static str {
    match config.get("LISTEN") {
        Some("unix") => return "unix",
        Some("tcp") => return "tcp",
        _ => {}
    }
    let chosen = fs::read_to_string(config.state().join("listen")).unwrap_or_default();
    let chosen: String = chosen.chars().filter(|c| !c.is_whitespace()).collect();
    if chosen == "tcp" { "tcp" } else { "unix" }
}

/// One feature's last build, from `$LG_STATE/build/<name>.state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Build {
    /// The feature.
    pub name: String,
    /// `ok`, `fail`, `unknown`, or `not-built` when there is no state file.
    pub state: &'static str,
    /// When the last good build finished.
    pub built_at: Option<String>,
    /// When the last build was tried.
    pub attempted_at: Option<String>,
    /// Why the last build failed: one of the core's fixed words.
    pub reason: Option<String>,
    /// What the last good build counted.
    pub count: Option<u64>,
    /// What it counted.
    pub count_unit: Option<String>,
    /// The count as the state file has it, for the plain line.
    #[serde(skip)]
    count_text: String,
}

/// Reads a feature's state file; `not-built` when there is none.
pub(crate) fn build_of(state_dir: &Path, name: &str) -> Build {
    let path = state_dir.join("build").join(format!("{name}.state"));
    let Ok(text) = fs::read_to_string(path) else {
        return Build {
            name: name.to_owned(),
            state: "not-built",
            built_at: None,
            attempted_at: None,
            reason: None,
            count: None,
            count_unit: None,
            count_text: String::new(),
        };
    };
    // The first line for a key, as `sed -n "s/^key=//p" | sed -n 1p` takes it.
    let get = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
            .unwrap_or_default()
            .to_owned()
    };
    let some = |value: String| (!value.is_empty()).then_some(value);
    let count_text = get("count");
    Build {
        name: name.to_owned(),
        state: match get("state").as_str() {
            "ok" => "ok",
            "fail" => "fail",
            _ => "unknown",
        },
        built_at: some(get("built_at")),
        attempted_at: some(get("attempted_at")),
        reason: some(get("reason")),
        count: count_text.parse().ok(),
        count_unit: some(get("count_unit")),
        count_text,
    }
}

/// What `status --json` prints.
#[derive(Debug, Serialize)]
pub struct Report {
    /// The document's version.
    pub schema: u32,
    /// The service.
    pub service: Service,
    /// `unix` or `tcp`.
    pub transport: &'static str,
    /// Each feature that is on, in name order.
    pub features: Vec<Build>,
}

/// The service, as the service manager has it.
#[derive(Debug, Serialize)]
pub struct Service {
    /// What the service manager says.
    pub state: State,
    /// The pid, while it runs.
    pub pid: Option<u32>,
}

/// Gathers what `status` reports.
pub fn report(config: &Config, features: &[Feature], service: &ServiceEnv) -> Report {
    let (state, pid) = service.state();
    Report {
        schema: 1,
        service: Service { state, pid },
        transport: listen_mode(config),
        features: features.iter().map(|f| build_of(config.state(), &f.name)).collect(),
    }
}

/// The plain lines of `status`, coloured when `color`.
///
/// # Errors
///
/// When `out` cannot be written.
pub fn write_text(report: &Report, config: &Config, color: bool, out: &mut dyn Write) -> io::Result<()> {
    let green = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green)));
    let yellow = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)));
    let red = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red))).bold();
    if report.service.state == State::Running {
        let pid = report.service.pid.map_or_else(|| "-".to_owned(), |pid| pid.to_string());
        writeln!(out, "{:<10} {} (pid {pid})", "service", paint("running", green, color))?;
    } else {
        writeln!(
            out,
            "{:<10} {}",
            "service",
            paint(report.service.state.word(), yellow, color)
        )?;
    }
    if report.transport == "unix" {
        writeln!(
            out,
            "{:<10} unix socket {}",
            "transport",
            config.get("SOCKET_PATH").unwrap_or_default()
        )?;
    } else {
        writeln!(
            out,
            "{:<10} tcp 127.0.0.1:{}",
            "transport",
            config.get("PORT").unwrap_or_default()
        )?;
    }
    for build in &report.features {
        if build.state == "not-built" {
            writeln!(out, "{:<10} not built yet", build.name)?;
            continue;
        }
        let text = match build.state {
            "ok" => paint("ok", green, color),
            "fail" => format!(
                "{} ({}) at {},",
                paint("FAIL", red, color),
                build.reason.as_deref().unwrap_or_default(),
                build.attempted_at.as_deref().unwrap_or_default()
            ),
            _ => paint("unknown", yellow, color),
        };
        let count = if build.count_text.is_empty() {
            String::new()
        } else {
            format!(
                ", {} {}",
                build.count_text,
                build.count_unit.as_deref().unwrap_or_default()
            )
        };
        writeln!(
            out,
            "{:<10} {text} last good build {}{count}",
            build.name,
            build.built_at.as_deref().unwrap_or("never")
        )?;
    }
    Ok(())
}

/// How many lines `logs` shows before it follows.
const LOG_LINES: usize = 100;

/// `logs [-f]`: the last 100 lines, and with `follow` whatever comes next. Returns the exit code. Following hands
/// the terminal to `tail -f` or `journalctl -f`, which run until interrupted.
///
/// # Errors
///
/// When `out` or `err` cannot be written.
pub fn logs(
    service: &ServiceEnv,
    root: &Path,
    follow: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<u8> {
    match service.kind() {
        Kind::Launchd => {
            let file = service.log_file();
            if !file.is_file() {
                writeln!(
                    err,
                    "lookingglass: no log yet at {} (the service has never started)",
                    file.display()
                )?;
                return Ok(1);
            }
            if follow {
                let mut tail = Command::new("tail");
                // -F: by name, so it goes on with the new file when `serve` rotates the log.
                tail.args(["-n", &LOG_LINES.to_string(), "-F"]).arg(&file);
                return run_inherited(&mut tail, err);
            }
            out.write_all(last_lines(&fs::read(&file)?, LOG_LINES))?;
            Ok(0)
        }
        Kind::Systemd => {
            let mut journal = Command::new(service.journalctl());
            journal.args([
                "--user",
                "-u",
                crate::service::UNIT,
                "-n",
                &LOG_LINES.to_string(),
                "--no-pager",
            ]);
            if follow {
                journal.arg("-f");
                return run_inherited(&mut journal, err);
            }
            match journal.stderr(Stdio::inherit()).output() {
                Ok(result) => {
                    out.write_all(&result.stdout)?;
                    Ok(exit_code(result.status))
                }
                Err(error) => {
                    writeln!(err, "lookingglass: cannot run journalctl: {error}")?;
                    Ok(1)
                }
            }
        }
        Kind::None => {
            writeln!(
                err,
                "lookingglass: no service manager for {}: run '{}/lookingglass serve' under a supervisor of your own",
                os_name(),
                root.display()
            )?;
            Ok(1)
        }
    }
}

/// The last `count` lines of `bytes`, byte for byte as `tail -n` gives them: a last line without a newline counts.
fn last_lines(bytes: &[u8], count: usize) -> &[u8] {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let start = body
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, byte)| **byte == b'\n')
        .nth(count.saturating_sub(1))
        .map_or(0, |(index, _)| index + 1);
    bytes.get(start..).unwrap_or_default()
}

/// Runs a command on this process's own streams and returns its exit code.
fn run_inherited(command: &mut Command, err: &mut dyn Write) -> io::Result<u8> {
    match command.status() {
        Ok(status) => Ok(exit_code(status)),
        Err(error) => {
            writeln!(
                err,
                "lookingglass: cannot run {}: {error}",
                command.get_program().display()
            )?;
            Ok(1)
        }
    }
}

fn exit_code(status: std::process::ExitStatus) -> u8 {
    status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1)
}

/// The system's name, as `uname -s` says it.
fn os_name() -> String {
    Command::new("uname")
        .arg("-s")
        .output()
        .ok()
        .map_or_default(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::check_text;

    fn config(state: &Path, extra: &str) -> Config {
        check_text(
            &format!("ALLOWED_LOGINS=a@example.com\nSOCKET_PATH=/s.sock\nPORT=18484\n{extra}"),
            Path::new("/c/lookingglass.conf"),
            state,
            Path::new("/h"),
        )
        .config
        .expect("passes")
    }

    #[test]
    fn last_lines_is_tail() {
        for (text, want) in [
            ("", ""),
            ("a", "a"),
            ("a\n", "a\n"),
            ("a\nb\nc\n", "b\nc\n"),
            ("a\nb\nc", "b\nc"),
            ("\n\n\n", "\n\n"),
        ] {
            assert_eq!(last_lines(text.as_bytes(), 2), want.as_bytes(), "{text:?}");
        }
    }

    #[test]
    fn listen_mode_follows_listen_then_the_installer() {
        let dir = tempfile::tempdir().expect("a directory");
        assert_eq!(
            listen_mode(&config(dir.path(), "")),
            "unix",
            "auto with no choice is unix"
        );
        fs::write(dir.path().join("listen"), "tcp\n").expect("written");
        assert_eq!(
            listen_mode(&config(dir.path(), "")),
            "tcp",
            "auto follows the installer"
        );
        assert_eq!(
            listen_mode(&config(dir.path(), "LISTEN=unix\n")),
            "unix",
            "an explicit LISTEN wins"
        );
    }

    #[test]
    fn the_lines_are_the_shells() {
        let dir = tempfile::tempdir().expect("a directory");
        fs::create_dir(dir.path().join("build")).expect("made");
        fs::write(
            dir.path().join("build/notes.state"),
            [
                "state=ok",
                "attempted_at=2026-12-18T14:00:00Z",
                "built_at=2026-12-18T14:00:00Z",
                "count=7",
            ]
            .join("\n")
                + "\ncount_unit=pages\nreason=\n",
        )
        .expect("written");
        fs::write(
            dir.path().join("build/status.state"),
            "state=fail\nattempted_at=2026-12-18T14:05:00Z\nbuilt_at=\ncount=\ncount_unit=\nreason=timeout\n",
        )
        .expect("written");
        let config = config(dir.path(), "");
        let report = Report {
            schema: 1,
            service: Service {
                state: State::NotLoaded,
                pid: None,
            },
            transport: "unix",
            features: ["notes", "sessions", "status"]
                .iter()
                .map(|name| build_of(dir.path(), name))
                .collect(),
        };
        let mut out = Vec::new();
        write_text(&report, &config, false, &mut out).expect("written");
        assert_eq!(
            String::from_utf8(out).expect("text"),
            [
                "service    not-loaded",
                "transport  unix socket /s.sock",
                "notes      ok last good build 2026-12-18T14:00:00Z, 7 pages",
                "sessions   not built yet",
                "status     FAIL (timeout) at 2026-12-18T14:05:00Z, last good build never",
                "",
            ]
            .join("\n"),
            "the shell's lines"
        );
        let json = serde_json::to_value(&report).expect("JSON");
        assert_eq!(json["features"][0]["count"], 7, "a count is a number");
        assert_eq!(json["features"][1]["state"], "not-built", "no state file");
        assert_eq!(json["features"][2]["reason"], "timeout", "a fixed word");
        assert_eq!(json["service"]["state"], "not-loaded", "the shell's word");
        assert!(!json.to_string().contains("/s.sock"), "no path in the document");
    }
}
