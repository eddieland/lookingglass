//! The one change lookingglass makes to tailscale: its own `serve` handler on `TS_HTTPS_PORT`.
//!
//! A port of the second half of `lib/tailscale.sh`. It never turns Funnel on, never resets the serve config and never
//! touches a handler that is not ours. The exit status of `tailscale serve` is not trusted either way: the serve
//! config is read back. A login or enablement link it prints never reaches our output.

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::build::log;
use crate::config::Config;
use crate::control::Control;
use crate::doctor::{self, DoctorEnv};
use crate::process;
use crate::status::listen_mode;
use crate::tailscale::{self, Serve};

/// How setting the handler up ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setup {
    /// `serve` points at our backend, already or now. `moved` says that the service was put on another transport.
    Done {
        /// Whether the transport changed.
        moved: bool,
    },
    /// It could not start: no CLI, not connected, no HTTPS for the tailnet, or an unreadable config.
    Failed,
    /// tailscale refused for lack of rights, and the manual steps were printed.
    Denied,
    /// The port already serves something that is not ours. Nothing was changed.
    Foreign,
}

impl Setup {
    /// The exit code `lg_ts_serve_setup` returns for it.
    pub const fn code(self) -> u8 {
        match self {
            Self::Done { .. } => 0,
            Self::Failed => 1,
            Self::Denied => 2,
            Self::Foreign => 4,
        }
    }
}

/// How one request to tailscale ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Taken,
    Denied,
    NotTaken,
}

/// The handler for this config.
#[derive(Debug)]
pub struct Handler<'a> {
    /// The config: the port, the transport and the socket.
    pub config: &'a Config,
    /// Where the tailscale CLI is, and the tests' hooks.
    pub env: &'a DoctorEnv,
    /// The service, which is restarted when its transport changes.
    pub control: &'a Control<'a>,
}

impl Handler<'_> {
    fn get(&self, key: &str) -> &str {
        self.config.get(key).unwrap_or_default()
    }

    fn target(&self, mode: &str) -> String {
        doctor::target(self.config, mode)
    }

    /// The transports `LISTEN` allows, best first.
    fn modes(&self) -> &'static [&'static str] {
        match self.get("LISTEN") {
            "unix" => &["unix"],
            "tcp" => &["tcp"],
            _ => &["unix", "tcp"],
        }
    }

    /// The serve config, `{}` when it is empty; `None` when the CLI failed, which must never read as "nothing is
    /// served".
    fn serve_config(&self, cli: &Path) -> Option<String> {
        let ran = doctor::tailscale_run(cli, self.env, &["serve", "status", "--json"]).filter(|ran| ran.success)?;
        Some(if ran.text().is_empty() {
            "{}".to_owned()
        } else {
            ran.stdout
        })
    }

    /// Runs `tailscale serve ARGS`, and returns both its streams.
    fn ask(&self, cli: &Path, args: &[&str]) -> String {
        doctor::tailscale_said(cli, self.env, args)
    }

    /// Asks for our handler on `mode`'s target.
    fn try_mode(&self, cli: &Path, mode: &str) -> Asked {
        let target = self.target(mode);
        let port = self.get("TS_HTTPS_PORT");
        let said = self.ask(cli, &["serve", "--bg", &format!("--https={port}"), &target]);
        if denied(&said) {
            return Asked::Denied;
        }
        if self
            .serve_config(cli)
            .is_some_and(|json| tailscale::serve_match(&json, port, &target) == Serve::Match)
        {
            return Asked::Taken;
        }
        log(&format!("tailscale did not accept the {mode} target {target}"));
        for line in said.lines().filter(|line| !line.trim().is_empty()).take(6) {
            log(&format!("  tailscale: {}", without_links(line)));
        }
        Asked::NotTaken
    }

    /// Removes the `/` mount on our port and nothing else. The caller has checked that it is ours.
    fn off(&self, cli: &Path) -> Asked {
        let port = self.get("TS_HTTPS_PORT");
        let said = self.ask(cli, &["serve", &format!("--https={port}"), "--set-path=/", "off"]);
        if denied(&said) {
            return Asked::Denied;
        }
        if self
            .serve_config(cli)
            .is_some_and(|json| tailscale::serve_match(&json, port, "unix:/") == Serve::Absent)
        {
            Asked::Taken
        } else {
            Asked::NotTaken
        }
    }

    /// Makes the backend listen where `serve` now points. Only `LISTEN=auto` can move; the choice is remembered in
    /// `<state>/listen`, and a running service is restarted onto it.
    fn adopt(&self, mode: &str) -> bool {
        if self.get("LISTEN") != "auto" || listen_mode(self.config) == mode {
            return false;
        }
        let file = self.config.state().join("listen");
        let _ignored = fs::create_dir_all(self.config.state());
        crate::serve::replace(&file, &format!("{mode}\n"));
        if listen_mode(self.config) != mode {
            log(&format!("cannot write {}", file.display()));
            return false;
        }
        log(&format!("transport is now {mode} (recorded in {})", file.display()));
        if self.control.restart_if_up().is_ok() {
            log("restarted the service onto it (if it was running)");
        } else {
            log("the service still listens on the old transport until it is restarted");
        }
        true
    }

    fn manual_steps(&self, cli: &Path, out: &mut dyn Write) {
        let (cli, user) = (cli.display(), process::user_name());
        let port = self.get("TS_HTTPS_PORT");
        let preferred = if self.get("LISTEN") == "tcp" { "tcp" } else { "unix" };
        let mut lines = vec![
            String::new(),
            format!("tailscale serve needs more rights than {user} has on this box, so nothing was changed."),
            "Run ONE of these yourself, then ./lookingglass install again:".to_owned(),
            String::new(),
            format!("  sudo {cli} serve --bg --https={port} {}", self.target(preferred)),
        ];
        if preferred == "unix" {
            lines.push("      preferred: only this user can open the socket".to_owned());
        }
        if self.get("LISTEN") != "unix" {
            lines.push(format!("  sudo {cli} set --operator={user}"));
            lines.push(format!(
                concat!(
                    "      lets the installer manage the 127.0.0.1:{} fallback itself; ",
                    "any local process can reach that port"
                ),
                self.get("PORT")
            ));
        }
        let _ignored = writeln!(out, "{}\n", lines.join("\n"));
    }

    /// Points `https://<this node>:TS_HTTPS_PORT/` at the backend. Safe to repeat.
    pub fn setup(&self, out: &mut dyn Write) -> Setup {
        let Some(cli) = doctor::tailscale_cli(self.env) else {
            log("tailscale CLI not found: install Tailscale and log in, then run ./lookingglass install again");
            return Setup::Failed;
        };
        // A logged-out node may exit non-zero and still print the document, so judge by the output.
        let text = doctor::tailscale_run(&cli, self.env, &["status", "--json"]).map_or_default(|ran| ran.stdout);
        let Some(status) = tailscale::status(&text) else {
            log("cannot read 'tailscale status': is tailscaled running?");
            return Setup::Failed;
        };
        if status.state != "Running" {
            log(&format!(
                "tailscale is not connected (state {}): run 'tailscale up', then ./lookingglass install again",
                status.state
            ));
            return Setup::Failed;
        }
        if !status.https {
            log("this tailnet has no HTTPS certificates: enable HTTPS on the DNS page of the Tailscale admin console,");
            log("then run ./lookingglass install again");
            return Setup::Failed;
        }
        let Some(json) = self.serve_config(&cli) else {
            log("cannot read 'tailscale serve status'");
            return Setup::Failed;
        };
        let port = self.get("TS_HTTPS_PORT");
        let url = doctor::url(self.config, &status.host);
        let holds = |mode: &str| tailscale::serve_match(&json, port, &self.target(mode));

        // Already ours? Then follow it: it may be the handler somebody added by hand with sudo.
        if let Some(mode) = self.modes().iter().find(|mode| holds(mode) == Serve::Match) {
            let _ignored = writeln!(out, "tailscale serve: {url} already points at {}", self.target(mode));
            let moved = self.adopt(mode);
            return Setup::Done { moved };
        }
        match holds("unix") {
            Serve::Absent => {}
            Serve::Error => {
                log("cannot parse 'tailscale serve status --json'");
                return Setup::Failed;
            }
            // With LISTEN forced, our own handler for the other transport is not foreign: replacing it is the request.
            Serve::Match | Serve::Foreign if ["unix", "tcp"].iter().any(|mode| holds(mode) == Serve::Match) => {}
            Serve::Match | Serve::Foreign => {
                log(&format!(
                    "tailnet HTTPS port {port} on this node already serves something else; it was left alone:"
                ));
                for line in tailscale::serve_describe(&json, port) {
                    log(&format!("  {line}"));
                }
                log("Set TS_HTTPS_PORT in the config to a free port (8443 or 10000), or remove that handler yourself.");
                return Setup::Foreign;
            }
        }
        self.add(&cli, &text, &url, out)
    }

    /// Adds our handler on the first transport tailscale takes and can use.
    fn add(&self, cli: &Path, status: &str, url: &str, out: &mut dyn Write) -> Setup {
        let version = tailscale::version(status);
        let mut refused = false;
        for mode in self.modes() {
            if *mode == "unix" && !has_unix(&version) {
                log(&format!(
                    "Tailscale {version} cannot proxy to a unix socket (needs 1.94 or later)"
                ));
                continue;
            }
            match self.try_mode(cli, mode) {
                Asked::Taken => {}
                Asked::Denied => {
                    refused = true;
                    log(&format!(
                        "tailscale refused the {mode} target: {} may not set it",
                        process::user_name()
                    ));
                    continue;
                }
                Asked::NotTaken => continue,
            }
            // A sandboxed tailscaled accepts a socket it cannot open. Only a 502 from a live backend proves that.
            if *mode == "unix"
                && self.modes().len() > 1
                && doctor::backend_answers(self.config)
                && doctor::probe_code(self.env, url) == "502"
            {
                log(&format!(
                    "tailscale accepted the socket but cannot open it (502): falling back to 127.0.0.1:{}",
                    self.get("PORT")
                ));
                if self.off(cli) != Asked::Taken {
                    log(concat!(
                        "could not remove the socket handler again; it stays, ",
                        "and the portal answers 502 until it is fixed"
                    ));
                    return Setup::Failed;
                }
                continue;
            }
            let _ignored = writeln!(out, "tailscale serve: {url} now points at {}", self.target(mode));
            let moved = self.adopt(mode);
            return Setup::Done { moved };
        }
        if refused {
            self.manual_steps(cli, out);
            return Setup::Denied;
        }
        log("tailscale serve is not configured");
        Setup::Failed
    }

    /// Takes our handler off the port. Anything that is not exactly ours stays. Says whether nothing of ours is left.
    pub fn remove(&self, out: &mut dyn Write) -> bool {
        let Some(cli) = doctor::tailscale_cli(self.env) else {
            let _ignored = writeln!(out, "tailscale serve: no tailscale CLI, nothing to remove");
            return true;
        };
        let Some(json) = self.serve_config(&cli) else {
            log("cannot read 'tailscale serve status'; the serve config was left as it is");
            return false;
        };
        let port = self.get("TS_HTTPS_PORT");
        let holds = ["unix", "tcp"].map(|mode| tailscale::serve_match(&json, port, &self.target(mode)));
        if holds.contains(&Serve::Error) {
            // "Cannot tell" must never read as "nothing of ours".
            log("cannot parse 'tailscale serve status --json'; the serve config was left as it is");
            return false;
        }
        if !holds.contains(&Serve::Match) {
            let _ignored = writeln!(
                out,
                "tailscale serve: no lookingglass handler on port {port} (anything else there was left alone)"
            );
            return true;
        }
        match self.off(&cli) {
            Asked::Taken => {
                let _ignored = writeln!(out, "tailscale serve: removed the handler on port {port}");
                true
            }
            Asked::Denied => {
                let _ignored = writeln!(out, "tailscale serve: removing the handler needs root. Manual step:");
                let _ignored = writeln!(out, "  sudo {} serve --https={port} --set-path=/ off", cli.display());
                false
            }
            Asked::NotTaken => {
                log(&format!("tailscale did not remove the handler on port {port}"));
                false
            }
        }
    }
}

/// Whether tailscale refused for lack of rights: it wants root, or this account as its operator.
fn denied(said: &str) -> bool {
    ["Access denied", "serve config denied", "must be root", "requires root"]
        .iter()
        .any(|words| said.contains(words))
}

/// The line with every `scheme://…` word replaced: tailscale can print a login or enablement link.
fn without_links(line: &str) -> String {
    line.split_inclusive(char::is_whitespace)
        .map(|word| {
            let end = word.trim_end().len();
            let (text, space) = word.split_at(end);
            text.find("://").map_or_else(
                || word.to_owned(),
                |at| {
                    let start = text
                        .get(..at)
                        .and_then(|scheme| scheme.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '+')))
                        .map_or(0, |before| before + 1);
                    format!("{}(link hidden){space}", text.get(..start).unwrap_or_default())
                },
            )
        })
        .collect()
}

/// Whether this Tailscale has the `unix:` target, which came with 1.94. An unknown version is left to the CLI.
fn has_unix(version: &str) -> bool {
    let mut parts = version.split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (1, 94),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_hidden_wherever_they_are_in_a_line() {
        assert_eq!(
            without_links("visit https://login.tailscale.com/a/SECRET now"),
            "visit (link hidden) now"
        );
        assert_eq!(without_links("(https://x/SECRET)"), "((link hidden)");
        assert_eq!(without_links("no link: here"), "no link: here");
    }

    #[test]
    fn the_unix_target_came_with_1_94() {
        for (version, has) in [
            ("1.94.0", true),
            ("1.106.4", true),
            ("2.0", true),
            ("1.92.5", false),
            ("0.99", false),
            ("-", true),
            ("1", true),
        ] {
            assert_eq!(has_unix(version), has, "{version}");
        }
    }
}
