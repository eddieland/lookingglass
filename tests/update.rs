//! `lookingglass update check` against a loopback release server (design/rust.md, PR 15's proof).
//!
//! The server plays the releases page: `/latest` redirects to a build's tag, and `/download/build-N/<file>` serves
//! that build's assets. The assets are build 53's real `SHA256SUMS` and signature, which the committed key made.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod loopback {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::process::{Command, Output};
    use std::sync::{Arc, Mutex};
    use std::thread;

    const SUMS_53: &str = include_str!("fixtures/release-53/SHA256SUMS");
    const SIG_53: &str = include_str!("fixtures/release-53/SHA256SUMS.minisig");

    /// A loopback release server: each path maps to a status line, extra headers and a body. It records the header
    /// lines of every request.
    struct Server {
        url: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Server {
        fn start(routes: HashMap<String, (&'static str, String, String)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let url = format!("http://{}", listener.local_addr().expect("address"));
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&requests);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                    let mut head = String::new();
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                        head.push_str(&line);
                        line.clear();
                    }
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                    seen.lock().expect("lock").push(head);
                    let (status, headers, body) =
                        routes
                            .get(&path)
                            .cloned()
                            .unwrap_or(("404 Not Found", String::new(), String::new()));
                    let response = format!(
                        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    drop(stream.write_all(response.as_bytes()));
                }
            });
            Self { url, requests }
        }

        /// A release server whose latest is `latest`, serving `sums` and `sig` as that build's assets.
        fn release(latest: u64, sums: &str, sig: &str) -> Self {
            let mut routes = HashMap::new();
            routes.insert(
                "/latest".to_owned(),
                ("302 Found", format!("Location: /tag/build-{latest}\r\n"), String::new()),
            );
            routes.insert(
                format!("/download/build-{latest}/SHA256SUMS"),
                ("200 OK", String::new(), sums.to_owned()),
            );
            routes.insert(
                format!("/download/build-{latest}/SHA256SUMS.minisig"),
                ("200 OK", String::new(), sig.to_owned()),
            );
            Self::start(routes)
        }

        fn check(&self, json: bool) -> Output {
            check_at(&self.url, json)
        }
    }

    fn check_at(url: &str, json: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lookingglass"));
        command.args(["--color", "never"]);
        if json {
            command.arg("--json");
        }
        command
            .args(["update", "check"])
            .env("LG_UPDATE_URL", url)
            .output()
            .expect("run lookingglass")
    }

    fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn a_signed_newer_release_is_reported_and_no_token_is_sent() {
        let server = Server::release(53, SUMS_53, SIG_53);
        let output = server.check(false);
        let text = stdout(&output);
        assert!(output.status.success(), "{text}");
        assert!(
            text.contains("the latest release is build 53 (commit 939bcc1), signed by a committed key"),
            "{text}"
        );
        let json = server.check(true);
        let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("one JSON document");
        assert_eq!(value["schema"], 1);
        assert_eq!(value["latest"]["build"], 53);
        assert_eq!(value["latest"]["commit"], "939bcc153cb6667a36ed0ff6f3065693163f04de");
        // This binary's number depends on the checkout: 0 with uncommitted changes, else its count of commits. The unit
        // tests cover both answers.
        let running = value["running"].as_u64().expect("a build number");
        assert_eq!(value["newer"], 53 > running, "running build {running}");
        let requests = server.requests.lock().expect("lock");
        assert_eq!(requests.len(), 6, "three requests a check: {requests:?}");
        for head in requests.iter() {
            assert!(!head.to_ascii_lowercase().contains("authorization"), "{head}");
            assert!(!head.to_ascii_lowercase().contains("cookie"), "{head}");
        }
    }

    #[test]
    fn a_changed_checksum_file_is_not_an_update() {
        let tampered = SUMS_53.replacen('6', "7", 1);
        let server = Server::release(53, &tampered, SIG_53);
        let output = server.check(false);
        assert_eq!(output.status.code(), Some(1));
        let text = stdout(&output);
        assert!(
            text.contains("FAIL  SHA256SUMS is not signed by a committed key"),
            "{text}"
        );
    }

    #[test]
    fn an_old_release_replayed_as_a_newer_build_is_not_an_update() {
        let server = Server::release(54, SUMS_53, SIG_53);
        let output = server.check(true);
        assert_eq!(output.status.code(), Some(1));
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("one JSON document");
        assert_eq!(value["latest"], serde_json::Value::Null);
        assert_eq!(value["newer"], false);
        let error = value["error"].as_str().expect("an error");
        assert!(error.contains("and the release is build 54"), "{error}");
    }

    #[test]
    fn a_missing_signature_or_no_latest_tag_is_not_an_update() {
        let mut routes = HashMap::new();
        routes.insert(
            "/latest".to_owned(),
            ("302 Found", "Location: /tag/build-53\r\n".to_owned(), String::new()),
        );
        routes.insert(
            "/download/build-53/SHA256SUMS".to_owned(),
            ("200 OK", String::new(), SUMS_53.to_owned()),
        );
        let server = Server::start(routes);
        let output = server.check(false);
        assert_eq!(output.status.code(), Some(1));
        assert!(stdout(&output).contains("cannot download SHA256SUMS.minisig of build 53"));

        let mut routes = HashMap::new();
        routes.insert(
            "/latest".to_owned(),
            ("200 OK", String::new(), "a page, not a redirect".to_owned()),
        );
        let server = Server::start(routes);
        let output = server.check(false);
        assert_eq!(output.status.code(), Some(1));
        assert!(stdout(&output).contains("the releases page did not name the latest build"));
    }

    #[test]
    fn a_replacement_url_that_is_not_loopback_is_refused() {
        let output = check_at("https://example.com", false);
        assert_eq!(output.status.code(), Some(1));
        assert!(stdout(&output).contains("LG_UPDATE_URL may only be http://127.0.0.1:<port>"));
    }
}
