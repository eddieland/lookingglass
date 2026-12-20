//! `lookingglass doctor`: a port of `lib/doctor.sh`. One line per check (`ok`, `warn` or `FAIL`), the tailnet URL
//! and a summary; exit 1 on any FAIL. A failed check never stops the run.
//!
//! Read-only: it changes nothing, downloads nothing, and never prints a login link or the content of a page. The
//! lines are the shell's, word for word, so the doctor checks in `tests/ops.sh` read either implementation. The
//! tailscale JSON is read here rather than by Node, so the shell's "no node to parse it with" cases do not arise.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::builder::styling::{AnsiColor, Color, Style};
use serde::Serialize;
use serde_json::Value;

use crate::color::paint;
use crate::config::Config;
use crate::feature::Feature;
use crate::process::{self, Ran, executable, find_in_path, user_name};
use crate::service::{Kind, LABEL, ServiceEnv, State};
use crate::status::{build_of, listen_mode};
use crate::tailscale::{self, Serve, js_string};

/// The environment the doctor reads beyond the config, gathered once.
#[derive(Debug, Clone, Default)]
pub struct DoctorEnv {
    /// `LG_ROOT`: the checkout.
    pub root: PathBuf,
    /// `LG_CACHE`: `<root>/.cache` when unset.
    pub cache: Option<PathBuf>,
    /// `LG_BIN`: `<root>/.bin` when unset.
    pub bin: Option<PathBuf>,
    /// `LG_NODE`: the node the shell found, if any.
    pub node: Option<PathBuf>,
    /// `LG_CADDY`: the caddy to check, `<bin>/caddy` when unset.
    pub caddy: Option<PathBuf>,
    /// `LG_TAILSCALE`: the tailscale CLI, outright.
    pub tailscale: Option<PathBuf>,
    /// `LG_TS_TIMEOUT`: seconds a tailscale call may take; 20 when unset.
    pub ts_timeout: Option<String>,
    /// `LG_TS_PROBE`: a command that answers for the tailnet URL.
    pub ts_probe: Option<OsString>,
    /// `LG_LOGINCTL`.
    pub loginctl: Option<OsString>,
    /// `LG_LINGER_DIR`: `/var/lib/systemd/linger` when unset.
    pub linger_dir: Option<PathBuf>,
    /// `PATH`, where the tailscale CLI is looked for.
    pub path: Option<OsString>,
}

impl DoctorEnv {
    /// The values from this process's environment, with `root` the checkout.
    pub fn from_process(root: PathBuf) -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        Self {
            root,
            cache: var("LG_CACHE").map(PathBuf::from),
            bin: var("LG_BIN").map(PathBuf::from),
            node: var("LG_NODE").map(PathBuf::from),
            caddy: var("LG_CADDY").map(PathBuf::from),
            tailscale: var("LG_TAILSCALE").map(PathBuf::from),
            ts_timeout: var("LG_TS_TIMEOUT").and_then(|v| v.into_string().ok()),
            ts_probe: var("LG_TS_PROBE"),
            loginctl: var("LG_LOGINCTL"),
            linger_dir: var("LG_LINGER_DIR").map(PathBuf::from),
            path: var("PATH"),
        }
    }

    fn cache(&self) -> PathBuf {
        self.cache.clone().unwrap_or_else(|| self.root.join(".cache"))
    }
}

/// What a check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// It is as it should be.
    Ok,
    /// Worth knowing; nothing is broken.
    Warn,
    /// Broken: doctor exits 1.
    Fail,
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    /// What it found.
    pub level: Level,
    /// The line, after the level.
    pub text: String,
}

/// What `doctor --json` prints.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    /// The document's version.
    pub schema: u32,
    /// Every check, in order.
    pub checks: Vec<Check>,
    /// The tailnet URL, when tailscale knows this node's name.
    pub url: Option<String>,
    /// How many checks passed.
    pub ok: usize,
    /// How many warned.
    pub warn: usize,
    /// How many failed.
    pub fail: usize,
}

impl Report {
    fn add(&mut self, level: Level, text: impl Into<String>) {
        match level {
            Level::Ok => self.ok += 1,
            Level::Warn => self.warn += 1,
            Level::Fail => self.fail += 1,
        }
        self.checks.push(Check {
            level,
            text: text.into(),
        });
    }
    fn ok(&mut self, text: impl Into<String>) {
        self.add(Level::Ok, text);
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.add(Level::Warn, text);
    }
    fn fail(&mut self, text: impl Into<String>) {
        self.add(Level::Fail, text);
    }

    /// The lines the shell prints, coloured when `color`.
    ///
    /// # Errors
    ///
    /// When `out` cannot be written.
    pub fn write_text(&self, color: bool, out: &mut dyn Write) -> io::Result<()> {
        for check in &self.checks {
            let (word, style) = match check.level {
                Level::Ok => ("ok", Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green)))),
                Level::Warn => ("warn", Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)))),
                Level::Fail => ("FAIL", Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red))).bold()),
            };
            let pad = " ".repeat(6 - word.len());
            writeln!(out, "{}{pad}{}", paint(word, style, color), check.text)?;
        }
        match &self.url {
            Some(url) => writeln!(out, "url   {url}")?,
            None => writeln!(out, "url   unknown (tailscale is not connected)")?,
        }
        writeln!(out, "doctor: {} ok, {} warn, {} FAIL", self.ok, self.warn, self.fail)
    }
}

/// What tailscale said about this node, for the checks after the first.
struct Node {
    connected: bool,
    host: Option<String>,
    tagged: bool,
}

/// Runs every check.
pub fn run(config: &Config, features: &[Feature], service: &ServiceEnv, env: &DoctorEnv) -> Report {
    let mut report = Report {
        schema: 1,
        ..Report::default()
    };
    let versions = Versions::read(&env.root);
    tools(&mut report, env, &versions, get(config, "HTTP_BACKEND") == "caddy");
    let node = tailscale_node(&mut report, env);
    vault(&mut report, config);
    transport(&mut report, config);
    service_checks(&mut report, service, env);
    builds(&mut report, config, features);
    http(&mut report, config, features);
    serve(&mut report, config, env, &node);
    report.url = node.host.as_deref().map(|host| url(config, host));
    report
}

// ---- tools ------------------------------------------------------------------------------------------------------

/// The pins in `lib/versions.sh`: its plain `KEY=value` lines.
#[derive(Debug, Default)]
pub(crate) struct Versions(Vec<(String, String)>);

impl Versions {
    pub(crate) fn read(root: &Path) -> Self {
        let text = fs::read_to_string(root.join("lib/versions.sh")).unwrap_or_default();
        Self(
            text.lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(key, value)| {
                    key.starts_with("LG_")
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                        && !value.contains(['"', '\'', '\\', '$', ' '])
                })
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect(),
        )
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
    }

    fn or_unknown(&self, key: &str) -> &str {
        self.get(key).unwrap_or("?")
    }
}

/// The text of `cmd args…` when it succeeds, else nothing: `v=$(cmd 2>/dev/null) || v=''`.
fn said(program: &Path, args: &[&str]) -> String {
    process::run(program, args).map_or_default(|ran| ran.text_if_ok().to_owned())
}

/// The pinned Node in the cache, `<cache>/node/node-v<version>-<os>-<arch>/bin/node`, as the shell looks for it.
pub(crate) fn pinned_node(cache: &Path, version: &str) -> Option<PathBuf> {
    let dir = cache.join("node");
    let prefix = format!("node-v{version}-");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(&prefix))
        .collect();
    names.sort();
    names
        .iter()
        .rev()
        .map(|name| dir.join(name).join("bin/node"))
        .find(|f| executable(f))
}

fn tools(report: &mut Report, env: &DoctorEnv, versions: &Versions, caddy_serves: bool) {
    let node_version = versions.get("LG_NODE_VERSION").unwrap_or_default();
    let node = env
        .node
        .clone()
        .filter(|n| executable(n))
        .or_else(|| pinned_node(&env.cache(), node_version));
    match node {
        None => report.fail(format!(
            "node {} is not installed: run ./lookingglass install",
            versions.or_unknown("LG_NODE_VERSION")
        )),
        Some(node) => {
            let said = said(&node, &["--version"]);
            if said == format!("v{node_version}") {
                report.ok(format!("node {said} (pinned)"));
            } else {
                report.fail(format!(
                    "node at {} says '{}', the pin is v{}",
                    node.display(),
                    nothing(&said),
                    versions.or_unknown("LG_NODE_VERSION")
                ));
            }
        }
    }

    // Caddy only matters while it is the server: with `HTTP_BACKEND=rust`, the default, it is not checked.
    if caddy_serves {
        caddy(report, env, versions);
    }
    release(report, env, versions);
}

/// The pinned Caddy, checked while it is the server.
fn caddy(report: &mut Report, env: &DoctorEnv, versions: &Versions) {
    let caddy_version = versions.get("LG_CADDY_VERSION").unwrap_or_default();
    let caddy = env
        .caddy
        .clone()
        .unwrap_or_else(|| env.bin.clone().unwrap_or_else(|| env.root.join(".bin")).join("caddy"));
    if executable(&caddy) {
        // `caddy version | sed -n '1s/[[:space:]].*//p'`: the first line up to its first blank, if it has one.
        let first = process::run(&caddy, &["version"])
            .map_or_default(|ran| ran.stdout.lines().next().unwrap_or_default().to_owned());
        let said = first.split_once(char::is_whitespace).map_or("", |(word, _)| word);
        if said == format!("v{caddy_version}") {
            report.ok(format!("caddy {said} (pinned)"));
        } else {
            report.fail(format!(
                "caddy at {} says '{}', the pin is v{}",
                caddy.display(),
                nothing(said),
                versions.or_unknown("LG_CADDY_VERSION")
            ));
        }
    } else {
        report.fail(format!(
            "caddy {} is not installed: run ./lookingglass install",
            versions.or_unknown("LG_CADDY_VERSION")
        ));
    }
}

/// The pinned lookingglass release, where one is built for this machine.
fn release(report: &mut Report, env: &DoctorEnv, versions: &Versions) {
    let build = versions.or_unknown("LG_RELEASE_BUILD");
    let Some(target) = release_target() else {
        report.warn(format!(
            "no lookingglass release is built for {} {}: every command runs as shell here",
            process::uname("-s"),
            process::uname("-m")
        ));
        return;
    };
    let release = env
        .cache()
        .join("release")
        .join(format!(
            "lookingglass-{}-{target}",
            versions.get("LG_RELEASE_BUILD").unwrap_or_default()
        ))
        .join("lookingglass");
    if !executable(&release) {
        report.fail(format!(
            "lookingglass build {build} is not installed: run ./lookingglass install"
        ));
        return;
    }
    let commit = versions.get("LG_RELEASE_COMMIT").unwrap_or_default();
    let line = process::run(&release, &["version"]).filter(|ran| ran.success);
    let pinned = line.as_ref().is_some_and(|ran| {
        let short: String = commit.chars().take(7).collect();
        ran.text()
            .strip_prefix("lookingglass ")
            .is_some_and(|rest| format!(" {rest}").contains(&format!(" build {build} ({short} ")))
    });
    if pinned {
        report.ok(format!("lookingglass build {build} (pinned)"));
    } else {
        report.fail(format!(
            "lookingglass at {} says '{}', the pin is build {build} from {}",
            release.display(),
            nothing(line.as_ref().map_or("", Ran::text)),
            versions.or_unknown("LG_RELEASE_COMMIT")
        ));
    }
}

/// The release target this machine runs, as `lg_release_target` names it.
fn release_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("linux", "x86_64") => Some("x86_64-unknown-linux-musl"),
        _ => None,
    }
}

const fn nothing(said: &str) -> &str {
    if said.is_empty() { "nothing" } else { said }
}

// ---- tailscale --------------------------------------------------------------------------------------------------

/// `lg_ts_cli`: `LG_TAILSCALE` outright, else `PATH`, else the places a launchd job's `PATH` leaves out.
fn tailscale_cli(env: &DoctorEnv) -> Option<PathBuf> {
    if let Some(cli) = &env.tailscale {
        return executable(cli).then(|| cli.clone());
    }
    find_in_path("tailscale", env.path.as_deref()).or_else(|| {
        [
            "/opt/homebrew/bin/tailscale",
            "/usr/local/bin/tailscale",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        ]
        .iter()
        .map(PathBuf::from)
        .find(|p| executable(p))
    })
}

/// `lg_ts ARGS…`: the CLI under its time limit.
fn tailscale_run(cli: &Path, env: &DoctorEnv, args: &[&str]) -> Option<Ran> {
    let secs = env.ts_timeout.as_deref().and_then(|s| s.parse().ok()).unwrap_or(20);
    process::within(Command::new(cli).args(args), Some(Duration::from_secs(secs)))
}

fn tailscale_node(report: &mut Report, env: &DoctorEnv) -> Node {
    let mut node = Node {
        connected: false,
        host: None,
        tagged: false,
    };
    let Some(cli) = tailscale_cli(env) else {
        report.fail("tailscale CLI not found");
        return node;
    };
    report.ok(format!("tailscale CLI at {}", cli.display()));
    // A logged-out node may exit non-zero and still print the document, so judge by the output.
    let json = tailscale_run(&cli, env, &["status", "--json"]).map_or_default(|ran| ran.stdout);
    let Some(status) = (!json.trim_end_matches('\n').is_empty())
        .then(|| tailscale::status(&json))
        .flatten()
    else {
        report.fail("tailscale state unknown: 'tailscale status --json' gave nothing usable (is tailscaled running?)");
        return node;
    };
    node.host = (status.host != "-").then(|| status.host.clone());
    node.tagged = status.tagged;
    if status.state != "Running" {
        if status.auth_pending {
            report.fail(format!(
                "tailscale is logged out (state {}, a login is waiting): run 'tailscale up'",
                status.state
            ));
        } else {
            report.fail(format!(
                "tailscale is not connected (state {}): run 'tailscale up'",
                status.state
            ));
        }
        return node;
    }
    node.connected = true;
    if status.online {
        report.ok("tailscale is logged in and connected");
    } else {
        report.warn("tailscale is logged in but the node reports offline");
    }
    if status.https {
        report.ok("the tailnet issues HTTPS certificates for this node");
    } else {
        report.fail("HTTPS is not enabled for this tailnet (admin console, DNS page): tailscale serve cannot work");
    }
    node
}

// ---- vault, transport, service, builds --------------------------------------------------------------------------

fn get<'a>(config: &'a Config, key: &str) -> &'a str {
    config.get(key).unwrap_or_default()
}

fn vault(report: &mut Report, config: &Config) {
    let path = get(config, "VAULT_PATH");
    if !Path::new(path).is_dir() {
        report.fail(format!("vault path {path} is not a directory"));
    } else if fs::read_dir(path).is_err() {
        report.fail(format!("vault path {path} is not readable by {}", user_name()));
    } else {
        report.ok(format!("vault path {path} is readable"));
    }
}

fn transport(report: &mut Report, config: &Config) {
    if listen_mode(config) == "unix" {
        let socket = get(config, "SOCKET_PATH");
        let Some(meta) = fs::metadata(socket).ok().filter(|m| m.file_type().is_socket()) else {
            report.fail(format!(
                "transport unix: no socket at {socket} (is the service running?)"
            ));
            return;
        };
        let mode = format!("{:o}", meta.permissions().mode() & 0o7777);
        if mode == "600" {
            report.ok(format!("transport unix: socket {socket} has mode 0600"));
        } else {
            report.fail(format!(
                "transport unix: socket {socket} has mode {mode}, not 0600: other users could forge a login"
            ));
        }
        return;
    }
    report.warn(format!(
        concat!(
            "transport tcp 127.0.0.1:{}: weaker than the unix socket, because any process on this box can connect ",
            "and set the identity header itself"
        ),
        get(config, "PORT")
    ));
    // The Rust server binds 127.0.0.1 in its code; only Caddy's generated file can say otherwise.
    if get(config, "HTTP_BACKEND") != "caddy" {
        return;
    }
    let caddyfile = config.state().join("Caddyfile");
    // grep -E '^[[:space:]]*bind[[:space:]]+127\.0\.0\.1[[:space:]]*$'
    let space = |c: char| c.is_ascii_whitespace() || c == '\u{b}';
    let binds = fs::read_to_string(&caddyfile).is_ok_and(|text| {
        text.lines().any(|line| {
            line.trim_start_matches(space)
                .strip_prefix("bind")
                .is_some_and(|rest| rest.starts_with(space) && rest.trim_matches(space) == "127.0.0.1")
        })
    });
    if binds {
        report.ok("transport tcp: Caddy binds 127.0.0.1 only");
    } else {
        report.fail(format!(
            "transport tcp: {} has no 'bind 127.0.0.1' line",
            caddyfile.display()
        ));
    }
}

fn service_checks(report: &mut Report, service: &ServiceEnv, env: &DoctorEnv) {
    match service.state() {
        (State::Running, pid) => {
            let pid = pid.map_or_else(|| "-".to_owned(), |pid| pid.to_string());
            report.ok(format!("service {LABEL} is running (pid {pid})"));
        }
        (State::Unsupported, _) => report.warn(format!(
            "no service manager on {}: nothing restarts 'lookingglass serve'",
            process::uname("-s")
        )),
        (State::NotInstalled, _) => report.fail("service is not installed: run ./lookingglass install"),
        (State::NotLoaded, _) => report.fail("service is installed but not started: run ./lookingglass start"),
        (State::NotRunning, _) => report.fail("service is not running (see ./lookingglass logs)"),
    }
    if service.kind() != Kind::Systemd {
        return;
    }
    let user = user_name();
    let dir = env
        .linger_dir
        .clone()
        .unwrap_or_else(|| PathBuf::from("/var/lib/systemd/linger"));
    let lingering = if dir.join(&user).exists() {
        Some(true)
    } else {
        let loginctl = env.loginctl.clone().unwrap_or_else(|| "loginctl".into());
        let shown = process::within(
            Command::new(loginctl).args(["show-user", &user, "-p", "Linger"]),
            Some(Duration::from_secs(10)),
        )
        .map_or_default(|ran| ran.stdout);
        if shown.contains("Linger=yes") {
            Some(true)
        } else if shown.contains("Linger=no") {
            Some(false)
        } else {
            None
        }
    };
    match lingering {
        Some(true) => report.ok("lingering is on: the service starts at boot"),
        Some(false) => report.warn(format!(
            "lingering is off: the service stops at logout (sudo loginctl enable-linger {user})"
        )),
        None => report.warn(format!(
            "cannot tell whether lingering is on (loginctl show-user {user} -p Linger)"
        )),
    }
}

/// A failed build keeps the last good one online, so it is a warning; a feature with no build at all shows up as a
/// FAIL in the HTTP checks.
fn builds(report: &mut Report, config: &Config, features: &[Feature]) {
    for feature in features {
        let build = build_of(config.state(), &feature.name);
        if build.state != "fail" {
            continue;
        }
        report.warn(format!(
            "the last {name} build failed ({reason}) at {at}; serving the build from {built}: see {log}",
            name = feature.name,
            reason = build.reason.as_deref().unwrap_or_default(),
            at = build.attempted_at.as_deref().unwrap_or_default(),
            built = build.built_at.as_deref().unwrap_or("never"),
            log = config
                .state()
                .join("build")
                .join(format!("{}.log", feature.name))
                .display(),
        ));
    }
}

// ---- the backend, asked directly --------------------------------------------------------------------------------

/// `lg_curl_backend PATH ARGS…`: curl the backend over whichever transport is live.
fn curl_backend(config: &Config, path: &str, args: &[&str]) -> Option<Ran> {
    let path = path.strip_prefix('/').unwrap_or(path);
    let mut command = Command::new("curl");
    command.args(["-q", "--max-time", "10"]).args(args);
    if listen_mode(config) == "unix" {
        command
            .args(["--unix-socket", get(config, "SOCKET_PATH")])
            .arg(format!("http://lookingglass/{path}"));
    } else {
        command.arg(format!("http://127.0.0.1:{}/{path}", get(config, "PORT")));
    }
    process::within(&mut command, None)
}

/// The HTTP status of one request to the backend; `000` when it does not answer.
fn code(config: &Config, path: &str, args: &[&str]) -> String {
    let mut all = vec!["-s", "-o", "/dev/null", "-w", "%{http_code}"];
    all.extend_from_slice(args);
    let said = curl_backend(config, path, &all).map_or_default(|ran| ran.text().to_owned());
    if said.len() == 3 && said.bytes().all(|b| b.is_ascii_digit()) {
        said
    } else {
        "000".to_owned()
    }
}

fn expect(report: &mut Report, want: &str, got: &str, text: &str) {
    if got == want {
        report.ok(format!("{text} ({got})"));
    } else if got == "000" {
        report.fail(format!("{text}: the backend did not answer"));
    } else {
        report.fail(format!("{text}: got {got}, want {want}"));
    }
}

fn http(report: &mut Report, config: &Config, features: &[Feature]) {
    let first = get(config, "ALLOWED_LOGINS").split(',').next().unwrap_or_default();
    let login: String = first.chars().filter(|c| *c != ' ' && *c != '\t').collect();
    let allowed = format!("Tailscale-User-Login: {login}");
    let got = code(config, "/", &["-H", &allowed]);
    expect(report, "200", &got, &format!("/ answers {login}"));
    let got = code(config, "/", &[]);
    expect(report, "403", &got, "/ refuses a request with no identity header");
    let got = code(
        config,
        "/",
        &["-H", "Tailscale-User-Login: lookingglass-doctor@invalid.example"],
    );
    expect(report, "403", &got, "/ refuses a login that is not in ALLOWED_LOGINS");
    let got = code(config, "/", &["-X", "POST", "-H", &allowed]);
    expect(report, "405", &got, "/ refuses POST: every route is read-only");
    for feature in features {
        let got = code(config, &format!("{}/", feature.route), &["-H", &allowed]);
        expect(report, "200", &got, &format!("{}/ responds", feature.route));
    }

    let body =
        curl_backend(config, "/status.json", &["-s", "-H", &allowed]).map_or_default(|ran| ran.text_if_ok().to_owned());
    if body.is_empty() {
        report.fail("/status.json: the backend gave no body");
        return;
    }
    let interval = get(config, "STATUS_INTERVAL");
    match status_json(&body, interval, now_ms()) {
        StatusJson::Fresh { age, state } => {
            report.ok(format!(
                "/status.json is valid JSON, generated {age} s ago (overall state: {state})"
            ));
        }
        StatusJson::Stale { age } => {
            report.fail(format!(
                "/status.json is stale: generated {age} s ago, the interval is {interval} s"
            ));
        }
        StatusJson::BadShape => report.fail("/status.json is JSON but has no generated_at or checks"),
        StatusJson::BadJson => report.fail("/status.json is not valid JSON"),
    }
}

/// What `/status.json` says about itself.
#[derive(Debug, PartialEq, Eq)]
enum StatusJson {
    Fresh { age: i64, state: String },
    Stale { age: i64 },
    BadShape,
    BadJson,
}

/// Stale is the status page's own rule: older than three intervals.
fn status_json(body: &str, fallback_interval: &str, now_ms: f64) -> StatusJson {
    let Ok(doc @ Value::Object(_)) = serde_json::from_str::<Value>(body) else {
        return StatusJson::BadJson;
    };
    let at = doc.get("generated_at").and_then(Value::as_str).and_then(parse_iso_ms);
    let interval = doc.get("interval").map_or(f64::NAN, js_number);
    let every = if interval > 0.0 {
        interval
    } else {
        Some(js_number(&Value::String(fallback_interval.to_owned())))
            .filter(|n| *n != 0.0 && !n.is_nan())
            .unwrap_or(60.0)
    };
    let (Some(at), true) = (at, doc.get("checks").is_some_and(Value::is_array)) else {
        return StatusJson::BadShape;
    };
    #[expect(clippy::cast_possible_truncation, reason = "an age in seconds fits an i64")]
    let age = ((now_ms - at) / 1000.0 + 0.5).floor() as i64;
    // `String(j.state)`: a missing state is "undefined", which passes the test below, as in the shell.
    let state = doc
        .get("state")
        .map_or_else(|| "undefined".to_owned(), |v| js_string(v, "null"));
    let state = if (1..=12).contains(&state.len()) && state.bytes().all(|b| b.is_ascii_lowercase()) {
        state
    } else {
        "unknown".to_owned()
    };
    #[expect(clippy::cast_precision_loss, reason = "an age in seconds is far below 2^52")]
    let too_old = age as f64 > 3.0 * every;
    if too_old {
        StatusJson::Stale { age }
    } else {
        StatusJson::Fresh { age, state }
    }
}

/// `Number(x)` for the forms a status document may hold.
fn js_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) if s.trim().is_empty() => 0.0,
        Value::String(s) => s.trim().parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Milliseconds since the epoch of an ISO 8601 time, as `Date.parse` reads the forms the status page writes:
/// `YYYY-MM-DD`, then optionally `THH:MM`, `:SS`, `.fraction` and `Z` or `±HH:MM`. A time with no zone is taken as
/// UTC (JavaScript would take local time; the status page always writes `Z`).
fn parse_iso_ms(text: &str) -> Option<f64> {
    let num = |s: &str| -> Option<i64> { s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten() };
    let (date, time) = text.split_once('T').map_or((text, None), |(d, t)| (d, Some(t)));
    let mut parts = date.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let (year, month, day) = (num(year)?, num(month)?, num(day)?);
    if !(1..=12).contains(&month) || !(1..=days_in(year, month)).contains(&day) {
        return None;
    }
    let mut ms = days_from_civil(year, month, day) * 86_400_000;
    let Some(time) = time else {
        #[expect(
            clippy::cast_precision_loss,
            reason = "milliseconds since the epoch fit an f64 exactly"
        )]
        return Some(ms as f64);
    };
    let (clock, offset_min) = if let Some(clock) = time.strip_suffix('Z') {
        (clock, 0)
    } else if let Some(at) = time.rfind(['+', '-']).filter(|&i| i >= 5) {
        let (clock, zone) = time.split_at(at);
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let (h, m) = zone.get(1..)?.split_once(':')?;
        if h.len() != 2 || m.len() != 2 {
            return None;
        }
        (clock, sign * (num(h)? * 60 + num(m)?))
    } else {
        (time, 0)
    };
    let (hms, fraction) = clock.split_once('.').map_or((clock, None), |(a, b)| (a, Some(b)));
    let mut fields = hms.split(':');
    let (h, m) = (fields.next()?, fields.next()?);
    let s = fields.next().unwrap_or("00");
    if fields.next().is_some() || h.len() != 2 || m.len() != 2 || s.len() != 2 {
        return None;
    }
    let (h, m, s) = (num(h)?, num(m)?, num(s)?);
    if h > 24 || m > 59 || s > 59 || (h == 24 && (m, s) != (0, 0)) {
        return None;
    }
    let frac_ms = match fraction {
        Some(f) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            let digits: String = f.chars().chain("000".chars()).take(3).collect();
            num(&digits)?
        }
        Some(_) => return None,
        None => 0,
    };
    ms += ((h * 60 + m - offset_min) * 60 + s) * 1000 + frac_ms;
    #[expect(
        clippy::cast_precision_loss,
        reason = "milliseconds since the epoch fit an f64 exactly"
    )]
    Some(ms as f64)
}

const fn days_in(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

// ---- tailscale serve and Funnel ---------------------------------------------------------------------------------

/// `lg_ts_target`: the proxy target for a transport, spelled as the serve config stores it.
fn target(config: &Config, mode: &str) -> String {
    if mode == "unix" {
        format!("unix:{}", get(config, "SOCKET_PATH"))
    } else {
        format!("http://127.0.0.1:{}", get(config, "PORT"))
    }
}

/// `lg_ts_url`: the address people open.
fn url(config: &Config, host: &str) -> String {
    match get(config, "TS_HTTPS_PORT") {
        "443" => format!("https://{host}/"),
        port => format!("https://{host}:{port}/"),
    }
}

fn serve(report: &mut Report, config: &Config, env: &DoctorEnv, node: &Node) {
    let unknown = |report: &mut Report, why: &str| {
        report.fail(format!("Funnel state unknown: {why}"));
        report.fail(format!("tailscale serve state unknown: {why}"));
    };
    let Some(cli) = tailscale_cli(env) else {
        unknown(report, "no tailscale CLI");
        return;
    };
    let Some(json) = tailscale_run(&cli, env, &["serve", "status", "--json"]).filter(|ran| ran.success) else {
        unknown(report, "'tailscale serve status --json' failed");
        return;
    };
    let json = if json.text().is_empty() {
        "{}".to_owned()
    } else {
        json.text().to_owned()
    };
    let port = get(config, "TS_HTTPS_PORT");

    // Funnel would put the portal on the public internet, where no identity header exists.
    match tailscale::funnel(&json) {
        None => report.fail("Funnel state unknown: cannot parse the serve config"),
        Some(on) if on.is_empty() => report.ok("Funnel is off"),
        Some(on) => {
            let (ours, other): (Vec<_>, Vec<_>) = on.iter().partition(|hp| hp.ends_with(&format!(":{port}")));
            let list = |items: &[&String]| items.iter().fold(String::new(), |all, hp| all + " " + hp);
            if ours.is_empty() {
                report.ok(format!("Funnel is off for port {port}"));
            } else {
                report.fail(format!(
                    concat!(
                        "FUNNEL IS ON for{}: THE PORTAL PORT IS OPEN TO THE PUBLIC INTERNET. ",
                        "Turn it off now: tailscale funnel --https={} off"
                    ),
                    list(&ours),
                    port
                ));
            }
            if !other.is_empty() {
                report.warn(format!("Funnel is on for{} (not the lookingglass port)", list(&other)));
            }
        }
    }

    let mode = listen_mode(config);
    let other = if mode == "tcp" { "unix" } else { "tcp" };
    let mut matched = false;
    match tailscale::serve_match(&json, port, &target(config, mode)) {
        Serve::Match => {
            matched = true;
            report.ok(format!(
                "tailscale serve: port {port} proxies / to {}",
                target(config, mode)
            ));
        }
        Serve::Absent => report.fail(format!(
            "tailscale serve has nothing on port {port}: run ./lookingglass install"
        )),
        Serve::Foreign if tailscale::serve_match(&json, port, &target(config, other)) == Serve::Match => {
            report.fail(format!(
                "tailscale serve points at {} but the backend listens on {mode}: run ./lookingglass install",
                target(config, other)
            ));
        }
        Serve::Foreign => {
            let described = tailscale::serve_describe(&json, port)
                .iter()
                .fold(String::new(), |all, line| all + line + ";");
            report.fail(format!(
                "tailscale serve port {port} does not point at lookingglass: {described}"
            ));
        }
        Serve::Error => report.fail("tailscale serve state unknown: cannot parse the serve config"),
    }

    if matched {
        probe(report, config, env, node);
    }
}

/// From the box itself: enough to tell "serve reaches Caddy" from "serve cannot open the backend".
fn probe(report: &mut Report, config: &Config, env: &DoctorEnv, node: &Node) {
    let Some(host) = node.host.as_deref().filter(|_| node.connected) else {
        return;
    };
    let address = url(config, host);
    let code = env.ts_probe.as_ref().map_or_else(
        || {
            let args = [
                "-q",
                "-sS",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--max-time",
                "10",
                &address,
            ];
            let said = process::run("curl", &args).map_or_default(|ran| ran.text().to_owned());
            if said.is_empty() { "000".to_owned() } else { said }
        },
        |probe| process::run(probe, &[&address]).map_or_default(|ran| ran.text().to_owned()),
    );
    match code.as_str() {
        "200" => report.ok("the tailnet URL reaches the backend from this box (200)"),
        "403" if node.tagged => {
            report.ok("the tailnet URL reaches the backend from this box (403: a tagged node carries no identity)");
        }
        "403" => report.ok("the tailnet URL reaches the backend from this box (403: this box's login is not allowed)"),
        "502" => report.fail("the tailnet URL answers 502: tailscale serve cannot reach the backend"),
        _ => report.warn(format!(
            "could not check the tailnet URL from this box (HTTP {code}): open it from another device"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_766_066_400_000.0; // 2025-12-18T14:00:00Z

    #[test]
    fn iso_times_parse_as_date_parse_does() {
        assert_eq!(
            parse_iso_ms("2025-12-18T14:00:00Z"),
            Some(NOW),
            "the status page's form"
        );
        assert_eq!(parse_iso_ms("2025-12-18T15:00:00+01:00"), Some(NOW), "an offset");
        assert_eq!(
            parse_iso_ms("2025-12-18T14:00:00.250Z"),
            Some(NOW + 250.0),
            "a fraction"
        );
        assert_eq!(parse_iso_ms("1970-01-01"), Some(0.0), "a date alone");
        assert!(parse_iso_ms("2024-02-29T00:00Z").is_some(), "a leap day");
        for bad in [
            "",
            "yesterday",
            "2025-13-01",
            "2025-02-30",
            "2025-12-18T25:00Z",
            "2025-12-18T14:00:00X",
        ] {
            assert_eq!(parse_iso_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn status_json_is_judged_as_the_shell_judges_it() {
        let doc = |at: &str, extra: &str| format!(r#"{{"generated_at":"{at}","interval":60,"checks":[]{extra}}}"#);
        assert_eq!(
            status_json(&doc("2025-12-18T13:59:00Z", r#","state":"ok""#), "60", NOW),
            StatusJson::Fresh {
                age: 60,
                state: "ok".to_owned()
            },
            "fresh"
        );
        assert_eq!(
            status_json(&doc("2025-12-18T13:56:59Z", ""), "60", NOW),
            StatusJson::Stale { age: 181 },
            "older than three intervals"
        );
        assert_eq!(
            status_json(&doc("2025-12-18T13:59:00Z", r#","state":"<b>""#), "60", NOW),
            StatusJson::Fresh {
                age: 60,
                state: "unknown".to_owned()
            },
            "an odd state is not echoed"
        );
        assert_eq!(
            status_json(r#"{"checks":[]}"#, "60", NOW),
            StatusJson::BadShape,
            "no time"
        );
        assert_eq!(
            status_json(r#"{"generated_at":"2025-12-18T14:00:00Z"}"#, "60", NOW),
            StatusJson::BadShape,
            "no checks"
        );
        assert_eq!(status_json("not json <b>", "60", NOW), StatusJson::BadJson, "not JSON");
        assert_eq!(status_json("[]", "60", NOW), StatusJson::BadJson, "an array");
    }

    #[test]
    fn plain_lines_are_the_shells() {
        let mut report = Report::default();
        report.ok("a");
        report.warn("b");
        report.fail("c");
        let mut out = Vec::new();
        report.write_text(false, &mut out).expect("written");
        assert_eq!(
            String::from_utf8(out).expect("text"),
            "ok    a\nwarn  b\nFAIL  c\nurl   unknown (tailscale is not connected)\ndoctor: 1 ok, 1 warn, 1 FAIL\n",
            "the shell's lines"
        );
    }
}
