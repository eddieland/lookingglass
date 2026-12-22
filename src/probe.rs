//! The probe a server runs against itself: the auth table and each route, asked through a real socket.
//!
//! `lookingglass selfcheck` asks it of a candidate on a private socket before a handover; the process a handover
//! started asks it of the live socket before it calls the handover done (design/rust.md, "Update without
//! downtime").
//!
//! It is a health check, not a security control: a candidate judges itself.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::config::Config;
use crate::feature::Feature;
use crate::web::Listen;

/// How long one request may take.
const REQUEST: Duration = Duration::from_secs(5);
/// A login no config allows: `.invalid` is reserved (RFC 2606).
const STRANGER: &str = "lookingglass-selfcheck@invalid.example";

/// One check and whether it passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What was asked, and what had to come back.
    pub text: String,
    /// Whether it did.
    pub passed: bool,
}

/// One request of the table: method, path, headers, the codes that pass, and what it checks.
type Row<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], &'a [u16], &'a str);

/// Asks the server at `listen` the auth table and each route of `features` that is on:
///
/// - `/` answers an allowed login with 200, and refuses with 403 no login, a login not on the list and a doubled
///   login header;
/// - a POST is 405;
/// - `/api/v1/portal.json` is 200;
/// - each feature's `route/` is 200, or 503 when it has no good build yet.
pub async fn ask(listen: &Listen, config: &Config, features: &[Feature]) -> Vec<Check> {
    let mut checks = Vec::new();
    let Some(login) = config.allowed_logins().find(|login| !login.is_empty()) else {
        checks.push(Check {
            text: "ALLOWED_LOGINS names a login to ask with".to_owned(),
            passed: false,
        });
        return checks;
    };
    let as_login = [("Tailscale-User-Login", login)];
    let table: [Row<'_>; 6] = [
        ("GET", "/", &as_login, &[200], "/ answers an allowed login"),
        ("GET", "/", &[], &[403], "/ refuses a request with no login"),
        (
            "GET",
            "/",
            &[("Tailscale-User-Login", STRANGER)],
            &[403],
            "/ refuses a login not on the list",
        ),
        (
            "GET",
            "/",
            &[("Tailscale-User-Login", login), ("Tailscale-User-Login", login)],
            &[403],
            "/ refuses a doubled login header",
        ),
        ("POST", "/", &as_login, &[405], "/ refuses POST"),
        (
            "GET",
            "/api/v1/portal.json",
            &as_login,
            &[200],
            "/api/v1/portal.json answers",
        ),
    ];
    for (method, path, headers, wanted, text) in table {
        checks.push(judge(listen, method, path, headers, wanted, text).await);
    }
    for feature in features.iter().filter(|feature| feature.enabled) {
        let path = format!("{}/", feature.route);
        let text = format!("{path} answers (or is 503 before its first build)");
        checks.push(judge(listen, "GET", &path, &as_login, &[200, 503], &text).await);
    }
    checks
}

/// Whether the server at `listen` answers an allowed login's request for `/` at all.
pub async fn answers(listen: &Listen, config: &Config) -> bool {
    let login = config
        .allowed_logins()
        .find(|login| !login.is_empty())
        .unwrap_or_default();
    status(listen, "GET", "/", &[("Tailscale-User-Login", login)]).await == Some(200)
}

async fn judge(
    listen: &Listen,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    wanted: &[u16],
    text: &str,
) -> Check {
    let got = status(listen, method, path, headers).await;
    let want = wanted.iter().map(u16::to_string).collect::<Vec<_>>().join(" or ");
    let said = got.map_or_else(|| "no answer".to_owned(), |code| code.to_string());
    Check {
        text: format!("{text} ({want}; got {said})"),
        passed: got.is_some_and(|code| wanted.contains(&code)),
    }
}

/// The status code of one request, on a connection of its own; `None` when nothing answered in time.
async fn status(listen: &Listen, method: &str, path: &str, headers: &[(&str, &str)]) -> Option<u16> {
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: lookingglass\r\nConnection: close\r\n");
    for (name, value) in headers {
        let _ignored = write!(request, "{name}: {value}\r\n");
    }
    request.push_str("\r\n");
    let exchange = async {
        let mut head = Vec::new();
        match listen {
            Listen::Unix(socket) => {
                exchange(tokio::net::UnixStream::connect(socket).await.ok()?, &request, &mut head).await
            }
            Listen::Tcp(port) => {
                exchange(
                    tokio::net::TcpStream::connect(("127.0.0.1", *port)).await.ok()?,
                    &request,
                    &mut head,
                )
                .await
            }
        }?;
        let line = String::from_utf8_lossy(&head);
        line.split_whitespace().nth(1)?.parse().ok()
    };
    tokio::time::timeout(REQUEST, exchange).await.ok().flatten()
}

/// Writes `request` and reads up to the end of the status line into `head`.
async fn exchange<S>(mut stream: S, request: &str, head: &mut Vec<u8>) -> Option<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut buffer = [0_u8; 256];
    while !head.contains(&b'\n') {
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 {
            break;
        }
        head.extend_from_slice(buffer.get(..read)?);
    }
    Some(())
}

/// The checks as plain lines, `ok    …` or `FAIL  …`, and a summary line, as `doctor` writes them.
pub fn lines(checks: &[Check], what: &str) -> String {
    let mut text = String::new();
    for check in checks {
        let word = if check.passed { "ok    " } else { "FAIL  " };
        let _ignored = writeln!(text, "{word}{}", check.text);
    }
    let failed = checks.iter().filter(|check| !check.passed).count();
    let _ignored = writeln!(text, "{what}: {} ok, {failed} FAIL", checks.len() - failed);
    text
}

/// Whether every check passed (and there was one).
pub fn passed(checks: &[Check]) -> bool {
    !checks.is_empty() && checks.iter().all(|check| check.passed)
}

/// `lookingglass selfcheck`: asks [`ask`] of the site this binary would serve.
///
/// The site has the live config and features, and is served on a private socket in the state directory. Prints a
/// line per check; exit 0 when every one passed.
pub fn selfcheck(config: &Config, features: &[Feature], out: &mut dyn std::io::Write) -> u8 {
    let socket = config.state().join(format!("selfcheck.{}.sock", std::process::id()));
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
        let _ignored = writeln!(out, "FAIL  cannot start the runtime");
        return 1;
    };
    let checks = runtime.block_on(on_socket(config, features, &socket));
    let _ignored = out.write_all(lines(&checks, "selfcheck").as_bytes());
    u8::from(!passed(&checks))
}

async fn on_socket(config: &Config, features: &[Feature], socket: &Path) -> Vec<Check> {
    let listen = Listen::Unix(socket.to_path_buf());
    let bound = match crate::web::bind(&listen).await {
        Ok(bound) => bound,
        Err(error) => {
            return vec![Check {
                text: format!("a private socket to ask on: {error}"),
                passed: false,
            }];
        }
    };
    let site = std::sync::Arc::new(crate::web::Site::new(config, features).without_access_log());
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let server = tokio::spawn(crate::web::serve_on(site, bound, async move {
        let mut stopped = stopped;
        let _ignored = stopped.wait_for(|stop| *stop).await;
    }));
    let checks = ask(&listen, config, features).await;
    stop.send_replace(true);
    match server.await {
        Ok(bound) => bound.close(),
        Err(_) => {
            let _ignored = std::fs::remove_file(socket);
        }
    }
    checks
}
