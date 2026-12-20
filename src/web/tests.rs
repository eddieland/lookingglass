//! The layers, asked directly: no socket. The end-to-end assertions are tests/core.sh's, run with
//! `HTTP_BACKEND=rust`.

use std::fs;
use std::os::unix::fs::symlink;

use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;

use super::*;

const LOGIN: &str = "someone@example.com";

struct Fixture {
    _dir: tempfile::TempDir,
    site: Site,
}

fn feature(name: &str, route: &str, slash: Slash, csp: &str, root_files: &[&str]) -> Feature {
    Feature {
        name: name.to_owned(),
        route: route.to_owned(),
        build: "./build.sh".to_owned(),
        interval: 60,
        title: name.to_owned(),
        summary: String::new(),
        csp: csp.to_owned(),
        slash,
        root_files: root_files.iter().map(|f| (*f).to_owned()).collect(),
        fingerprint: None,
        timeout: 60,
        enabled: true,
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
    fs::write(path, text).expect("written");
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("a directory");
    let state = fs::canonicalize(dir.path()).expect("real");
    write(&state.join("site/index.html"), "<p>portal</p>");
    write(&state.join("site/assets/lg.css"), "body{}");
    for code in ["403", "404", "503"] {
        write(
            &state.join(format!("site/errors/{code}.html")),
            &format!("<p>stub {code}</p>"),
        );
    }
    let version = state.join("www/alpha/versions/1");
    write(&version.join("index.html"), "<p>alpha</p>");
    write(&version.join("page.html"), "<p>alpha page</p>");
    write(&version.join("sub/index.html"), "<p>alpha sub</p>");
    write(&version.join("404.html"), "<p>alpha own 404</p>");
    write(&version.join("status.json"), "{}");
    write(&version.join(".secret"), "hidden");
    write(
        &version.join("big.html"),
        &"<p>words worth compressing</p>\n".repeat(40),
    );
    write(&state.join("outside.txt"), "outside");
    symlink(state.join("outside.txt"), version.join("escape.txt")).expect("a link");
    symlink("versions/1", state.join("www/alpha/current")).expect("a link");
    write(&state.join("www/beta/versions/1/index.html"), "<p>beta</p>");
    symlink("versions/1", state.join("www/beta/current")).expect("a link");
    let features = [
        feature("alpha", "/alpha", Slash::Redirect, "", &["status.json"]),
        feature(
            "beta",
            "/beta",
            Slash::Both,
            "default-src 'self'; frame-ancestors 'self'",
            &[],
        ),
        feature("gamma", "/gamma", Slash::Redirect, "", &[]),
    ];
    write(&version.join("alpha.json"), "{\"alpha\":1}");
    let site = Site::with_auth(&state, "unix", &features, Box::new(TailscaleHeader::new([LOGIN])));
    Fixture { _dir: dir, site }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
    }
}

fn ask_with(site: &Site, method: &Method, target: &str, headers: &[(&str, &str)]) -> Answer {
    let mut builder = Request::builder().method(method.clone()).uri(target);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let (response, _login) = site.respond(&builder.body(()).expect("a request"));
    let status = response.status();
    let headers = response.headers().clone();
    let body = futures_body(response.into_body());
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

fn futures_body(body: Full<Bytes>) -> Bytes {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime")
        .block_on(body.collect())
        .map_or_default(http_body_util::Collected::to_bytes)
}

fn ask(site: &Site, target: &str) -> Answer {
    ask_with(site, &Method::GET, target, &[(auth::LOGIN_HEADER, LOGIN)])
}

#[test]
fn nothing_is_served_before_auth() {
    let f = fixture();
    for target in [
        "/",
        "/assets/lg.css",
        "/alpha/",
        "/alpha",
        "/status.json",
        "/gamma/",
        "/nope",
        "/alpha/.secret",
    ] {
        for method in [Method::GET, Method::HEAD, Method::POST, Method::OPTIONS, Method::DELETE] {
            let answer = ask_with(&f.site, &method, target, &[]);
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "{method} {target} without a login"
            );
            assert_eq!(answer.header("content-security-policy"), DENIED_CSP, "the 403 policy");
            assert_eq!(answer.header("cache-control"), "no-store", "never stored");
            assert!(answer.header("etag").is_empty(), "no validator on an error");
        }
    }
}

/// design/http.md, "What cannot change state": every route is behind auth, answers only GET and HEAD, and none is
/// named like an action.
#[test]
fn the_router_walk() {
    let f = fixture();
    let routes = f.site.routes();
    assert!(routes.len() > 10, "the walk sees every kind of route: {routes:?}");
    for route in &routes {
        for word in ["update", "reload", "admin", "restart", "login", "logout"] {
            assert!(!route.contains(word), "{route} is named like an action");
        }
        for method in [
            Method::GET,
            Method::HEAD,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::PATCH,
        ] {
            let denied = ask_with(&f.site, &method, route, &[]);
            assert_eq!(denied.status, StatusCode::FORBIDDEN, "{method} {route} without a login");
            let answer = ask_with(&f.site, &method, route, &[(auth::LOGIN_HEADER, LOGIN)]);
            if method == Method::GET || method == Method::HEAD {
                assert_ne!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {route}");
            } else {
                assert_eq!(
                    answer.status,
                    StatusCode::METHOD_NOT_ALLOWED,
                    "{method} {route} with a login"
                );
            }
        }
    }
}

#[test]
fn the_api() {
    let f = fixture();
    let portal = ask(&f.site, "/api/v1/portal.json");
    assert_eq!(portal.status, StatusCode::OK, "portal.json");
    assert_eq!(portal.header("content-type"), "application/json", "its type");
    let json: serde_json::Value = serde_json::from_str(&portal.body).expect("JSON");
    assert_eq!(json["transport"], "unix", "the transport");
    assert_eq!(json["features"][0]["name"], "alpha", "the features, in order");
    assert_eq!(json["features"][0]["state"], "not-built", "no state file yet");
    assert!(!portal.body.contains(f.site.state.to_str().unwrap_or("/")), "no path");
    let alpha = ask(&f.site, "/api/v1/alpha.json");
    assert_eq!(
        (alpha.status, alpha.body.as_str()),
        (StatusCode::OK, "{\"alpha\":1}"),
        "a feature's own JSON"
    );
    assert_eq!(
        ask(&f.site, "/api/v1/beta.json").status,
        StatusCode::NOT_FOUND,
        "a feature without one"
    );
    assert_eq!(
        ask(&f.site, "/api/v1/gamma.json").status,
        StatusCode::SERVICE_UNAVAILABLE,
        "not built"
    );
    assert_eq!(
        ask(&f.site, "/api/v1/nope.json").status,
        StatusCode::NOT_FOUND,
        "no such feature"
    );
    assert_eq!(ask(&f.site, "/api/v1/").status, StatusCode::NOT_FOUND, "no index");
}

#[test]
fn the_event_route() {
    let f = fixture();
    let events = ask(&f.site, "/api/v1/events");
    assert_eq!(events.status, StatusCode::OK, "events");
    assert_eq!(events.header("content-type"), "text/event-stream", "its type");
    assert_eq!(events.header("cache-control"), "no-store", "never cached");
    assert_eq!(events.header("x-content-type-options"), "nosniff", "the common headers");
    let refused = ask_with(&f.site, &Method::GET, "/api/v1/events", &[]);
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "no login, no stream");
    assert_eq!(
        refused.header("content-type"),
        "text/html; charset=utf-8",
        "the 403 page"
    );
    let request = |login: bool| {
        let builder = Request::builder().uri("/api/v1/events");
        let builder = if login {
            builder.header(auth::LOGIN_HEADER, LOGIN)
        } else {
            builder
        };
        builder.body(()).expect("a request")
    };
    let (marked, _) = f.site.respond(&request(true));
    assert!(marked.extensions().get::<Streams>().is_some(), "the stream is marked");
    let (denied, _) = f.site.respond(&request(false));
    assert!(
        denied.extensions().get::<Streams>().is_none(),
        "a 403 is never a stream"
    );
    assert_eq!(
        ask(&f.site, "/api/v1/events/").status,
        StatusCode::NOT_FOUND,
        "only the one path"
    );
}

#[test]
fn only_get_and_head_pass() {
    let f = fixture();
    for method in [
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::PATCH,
        Method::OPTIONS,
    ] {
        let answer = ask_with(&f.site, &method, "/", &[(auth::LOGIN_HEADER, LOGIN)]);
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(answer.header("allow"), "GET, HEAD", "{method}: Allow");
    }
    assert_eq!(
        ask_with(&f.site, &Method::HEAD, "/", &[(auth::LOGIN_HEADER, LOGIN)]).status,
        StatusCode::OK,
        "HEAD"
    );
}

#[test]
fn the_request_form_is_checked_first() {
    let f = fixture();
    for target in ["*", "http://evil.example/"] {
        for login in [&[(auth::LOGIN_HEADER, LOGIN)][..], &[]] {
            let answer = ask_with(&f.site, &Method::OPTIONS, target, login);
            assert_eq!(
                answer.status,
                StatusCode::BAD_REQUEST,
                "{target}, login: {}",
                !login.is_empty()
            );
        }
    }
}

#[test]
fn the_routes() {
    let f = fixture();
    let cases = [
        ("/", 200, "<p>portal</p>"),
        ("/assets/lg.css", 200, "body{}"),
        ("/assets/", 404, "<p>stub 404</p>"),
        ("/index.html", 404, "<p>stub 404</p>"),
        ("/errors/404.html", 404, "<p>stub 404</p>"),
        ("/status.json", 200, "{}"),
        ("/alpha/", 200, "<p>alpha</p>"),
        ("/alpha/page", 200, "<p>alpha page</p>"),
        ("/alpha/page.html", 200, "<p>alpha page</p>"),
        ("/alpha/sub/", 200, "<p>alpha sub</p>"),
        ("/alpha/nope", 404, "<p>alpha own 404</p>"),
        ("/alpha/page/", 404, "<p>alpha own 404</p>"),
        ("/alpha/.secret", 404, "<p>stub 404</p>"),
        ("/alpha/escape.txt", 404, "<p>alpha own 404</p>"),
        ("/alpha/./page", 404, "<p>stub 404</p>"),
        ("/alpha//page", 404, "<p>stub 404</p>"),
        ("/beta", 200, "<p>beta</p>"),
        ("/beta/", 200, "<p>beta</p>"),
        ("/gamma/", 503, "<p>stub 503</p>"),
        ("/gamma", 308, ""),
        ("/nope", 404, "<p>stub 404</p>"),
    ];
    for (target, status, body) in cases {
        let answer = ask(&f.site, target);
        assert_eq!(answer.status.as_u16(), status, "{target}: status");
        assert_eq!(answer.body, body, "{target}: body");
    }
}

#[test]
fn redirects() {
    let f = fixture();
    let alpha = ask(&f.site, "/alpha");
    assert_eq!(alpha.status, StatusCode::PERMANENT_REDIRECT, "SLASH=redirect");
    assert_eq!(alpha.header("location"), "/alpha/", "to the slash");
    let sub = ask(&f.site, "/alpha/sub?x=1");
    assert_eq!(
        sub.status,
        StatusCode::PERMANENT_REDIRECT,
        "a directory without its slash"
    );
    assert_eq!(sub.header("location"), "/alpha/sub/?x=1", "the query is kept");
}

#[test]
fn policies() {
    let f = fixture();
    let beta = ask(&f.site, "/beta/");
    assert_eq!(
        beta.header("content-security-policy"),
        "default-src 'self'; frame-ancestors 'self'",
        "its own"
    );
    assert_eq!(beta.header("x-frame-options"), "SAMEORIGIN", "agrees with its policy");
    let alpha = ask(&f.site, "/alpha/");
    assert_eq!(
        alpha.header("content-security-policy"),
        PORTAL_CSP,
        "the portal's by default"
    );
    assert_eq!(alpha.header("x-frame-options"), "DENY", "no frames");
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cache-control", "no-cache"),
    ] {
        assert_eq!(alpha.header(name), value, "{name}");
    }
    assert!(alpha.header("server").is_empty(), "no Server header");
}

#[test]
fn validators_ranges_and_gzip() {
    let f = fixture();
    let first = ask(&f.site, "/alpha/page");
    let tag = first.header("etag").to_owned();
    assert!(tag.starts_with('"'), "a strong ETag: {tag}");
    let again = ask_with(
        &f.site,
        &Method::GET,
        "/alpha/page",
        &[(auth::LOGIN_HEADER, LOGIN), ("if-none-match", &tag)],
    );
    assert_eq!(again.status, StatusCode::NOT_MODIFIED, "a repeat visit");
    let denied = ask_with(&f.site, &Method::GET, "/", &[("if-none-match", "*")]);
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "a 403 never becomes a 304");

    let part = ask_with(
        &f.site,
        &Method::GET,
        "/alpha/page",
        &[(auth::LOGIN_HEADER, LOGIN), ("range", "bytes=0-3")],
    );
    assert_eq!(
        (part.status, part.body.as_str()),
        (StatusCode::PARTIAL_CONTENT, "<p>a"),
        "one range"
    );
    let error = ask_with(
        &f.site,
        &Method::GET,
        "/nope",
        &[(auth::LOGIN_HEADER, LOGIN), ("range", "bytes=0-3")],
    );
    assert_eq!(error.body, "<p>stub 404</p>", "an error page is never cut");

    let zipped = ask_with(
        &f.site,
        &Method::GET,
        "/alpha/big",
        &[(auth::LOGIN_HEADER, LOGIN), ("accept-encoding", "gzip")],
    );
    assert_eq!(zipped.header("content-encoding"), "gzip", "compressed");
    assert!(zipped.header("etag").ends_with("-gzip\""), "its own ETag");
    assert_eq!(zipped.header("vary"), "Accept-Encoding", "Vary");
    let small = ask_with(
        &f.site,
        &Method::GET,
        "/alpha/page",
        &[(auth::LOGIN_HEADER, LOGIN), ("accept-encoding", "gzip")],
    );
    assert!(small.header("content-encoding").is_empty(), "too small to compress");
}
