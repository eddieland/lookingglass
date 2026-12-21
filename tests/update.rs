//! `lookingglass update` against a loopback release server (design/rust.md, PR 15's proof).
//!
//! The server plays the releases page: `/latest` redirects to a build's tag, and `/download/build-N/<file>` serves
//! that build's assets. `update check` gets build 53's real `SHA256SUMS` and signature, which the committed key made.
//! The staging tests get made-up releases, signed by a key generated for the test: the binary itself accepts only
//! the committed keys, so those call the library.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod loopback {
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use lookingglass::update::{Error, Source};
    use sha2::{Digest as _, Sha256};

    const SUMS_53: &str = include_str!("fixtures/release-53/SHA256SUMS");
    const SIG_53: &str = include_str!("fixtures/release-53/SHA256SUMS.minisig");

    /// A status line, extra headers and a body for each path.
    type Routes = HashMap<String, (&'static str, String, Vec<u8>)>;

    /// A loopback release server: each path maps to a status line, extra headers and a body. It records the header
    /// lines of every request.
    struct Server {
        url: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Server {
        fn start(routes: Routes) -> Self {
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
                            .unwrap_or(("404 Not Found", String::new(), Vec::new()));
                    let response = format!(
                        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    drop(stream.write_all(&[response.as_bytes(), &body].concat()));
                }
            });
            Self { url, requests }
        }

        /// A release server whose latest is `latest`, serving `sums` and `sig` as that build's assets.
        fn release(latest: u64, sums: &str, sig: &str) -> Self {
            Self::start(Self::routes(latest, sums, sig))
        }

        /// What [`Self::release`] serves.
        fn routes(latest: u64, sums: &str, sig: &str) -> Routes {
            let mut routes = HashMap::new();
            routes.insert(
                "/latest".to_owned(),
                ("302 Found", format!("Location: /tag/build-{latest}\r\n"), Vec::new()),
            );
            routes.insert(
                format!("/download/build-{latest}/SHA256SUMS"),
                ("200 OK", String::new(), sums.as_bytes().to_vec()),
            );
            routes.insert(
                format!("/download/build-{latest}/SHA256SUMS.minisig"),
                ("200 OK", String::new(), sig.as_bytes().to_vec()),
            );
            routes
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
            ("302 Found", "Location: /tag/build-53\r\n".to_owned(), Vec::new()),
        );
        routes.insert(
            "/download/build-53/SHA256SUMS".to_owned(),
            ("200 OK", String::new(), SUMS_53.as_bytes().to_vec()),
        );
        let server = Server::start(routes);
        let output = server.check(false);
        assert_eq!(output.status.code(), Some(1));
        assert!(stdout(&output).contains("cannot download SHA256SUMS.minisig of build 53"));

        let mut routes = HashMap::new();
        routes.insert(
            "/latest".to_owned(),
            ("200 OK", String::new(), b"a page, not a redirect".to_vec()),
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

    const TARGET: &str = "aarch64-apple-darwin";
    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
    const NAME: &str = "lookingglass-60-aarch64-apple-darwin";

    /// A stand-in for a release's binary, which reports `build` and `commit`.
    fn program(build: u64, commit: &str, dirty: bool) -> String {
        format!("#!/bin/sh\necho '{{\"schema\":1,\"build\":{build},\"commit\":\"{commit}\",\"dirty\":{dirty}}}'\n")
    }

    /// A tarball of `entries`: a raw name (not checked, as an attacker's would not be), a kind, a mode and a body.
    fn tarball(entries: &[(&str, tar::EntryType, u32, &str)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(gz);
        for (name, kind, mode, body) in entries {
            let mut header = tar::Header::new_ustar();
            for (to, from) in header.as_old_mut().name.iter_mut().zip(name.bytes()) {
                *to = from;
            }
            header.set_entry_type(*kind);
            header.set_mode(*mode);
            header.set_size(body.len() as u64);
            if kind.is_symlink() {
                header.set_link_name("/etc").expect("a link name");
            }
            header.set_cksum();
            builder.append(&header, body.as_bytes()).expect("an entry");
        }
        builder.into_inner().expect("a tar").finish().expect("a gzip")
    }

    fn good() -> Vec<u8> {
        let binary = program(60, COMMIT, false);
        tarball(&[
            (&format!("{NAME}/"), tar::EntryType::Directory, 0o755, ""),
            (&format!("{NAME}/lookingglass"), tar::EntryType::Regular, 0o755, &binary),
            (
                &format!("{NAME}/share/page.html"),
                tar::EntryType::Regular,
                0o666,
                "page",
            ),
        ])
    }

    /// Publishes `sent` as build 60, with `signed`'s checksum signed by a new key, and stages it into `releases`.
    fn stage(signed: &[u8], sent: &[u8], releases: &Path) -> Result<PathBuf, Error> {
        let pair = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).expect("a key");
        let digest = Sha256::digest(signed).iter().fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("a string takes it");
            hex
        });
        let sums = format!("{digest}  {NAME}.tar.gz\n");
        let comment = format!("lookingglass build=60 commit={COMMIT}");
        let signature = minisign::sign(Some(&pair.pk), &pair.sk, sums.as_bytes(), Some(&comment), None)
            .expect("a signature")
            .into_string();
        let mut routes = Server::routes(60, &sums, &signature);
        routes.insert(
            format!("/download/build-60/{NAME}.tar.gz"),
            ("200 OK", String::new(), sent.to_vec()),
        );
        let server = Server::start(routes);
        let source = Source::loopback(&server.url).expect("a loopback URL");
        let key = minisign_verify::PublicKey::from_base64(&pair.pk.to_base64()).expect("the key");
        let release = source.latest(&[key], TARGET).expect("the release is signed");
        source.stage(&release, releases)
    }

    /// Asserts that `releases` is empty or was never made: a refusal leaves nothing behind.
    fn nothing_in(releases: &Path) {
        let left: Vec<_> =
            fs::read_dir(releases).map_or_default(|dir| dir.flatten().map(|entry| entry.file_name()).collect());
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_good_release_is_unpacked_privately_and_used_again() {
        let dir = tempfile::tempdir().expect("a directory");
        let releases = dir.path().join("releases");
        let binary = stage(&good(), &good(), &releases).expect("staged");
        assert_eq!(binary, releases.join("60/lookingglass"));
        let mode = |path: &str| fs::metadata(releases.join(path)).expect(path).permissions().mode() & 0o777;
        assert_eq!(mode("60/lookingglass") & 0o177, 0o100);
        assert_eq!(mode("60/share/page.html") & 0o177, 0);
        assert_eq!(
            fs::read_dir(&releases).expect("releases").count(),
            1,
            "no staging is left"
        );
        // The second time the tarball is not needed.
        assert_eq!(stage(b"gone", b"gone", &releases), Ok(binary.clone()));
        // A directory that is not that release is replaced.
        fs::write(&binary, "#!/bin/sh\nexit 1\n").expect("break it");
        assert_eq!(stage(&good(), &good(), &releases), Ok(binary.clone()));
        assert_eq!(
            fs::read_to_string(&binary).expect("the binary"),
            program(60, COMMIT, false)
        );
    }

    #[test]
    fn a_tarball_that_is_not_the_signed_one_is_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        let mut served = good();
        served.push(0);
        assert_eq!(
            stage(&good(), &served, dir.path()),
            Err(Error::BadChecksum(format!("{NAME}.tar.gz")))
        );
        nothing_in(dir.path());
    }

    #[test]
    fn links_and_entries_outside_the_release_are_refused() {
        let regular = tar::EntryType::Regular;
        let root = tempfile::tempdir().expect("a directory");
        let releases = root.path().join("releases");
        let absolute = root.path().join("absolute").display().to_string();
        let inside = format!("{NAME}/link");
        let climbs = format!("{NAME}/../../escaped");
        for (name, kind) in [
            (inside.as_str(), tar::EntryType::Symlink),
            (inside.as_str(), tar::EntryType::Link),
            (inside.as_str(), tar::EntryType::Fifo),
            (climbs.as_str(), regular),
            ("../escaped", regular),
            (absolute.as_str(), regular),
            ("other/lookingglass", regular),
        ] {
            let bytes = tarball(&[(name, kind, 0o755, "")]);
            let refused = stage(&bytes, &bytes, &releases);
            assert!(matches!(refused, Err(Error::BadTarball { .. })), "{name}: {refused:?}");
            nothing_in(&releases);
        }
        assert_eq!(
            fs::read_dir(root.path()).expect("the root").count(),
            1,
            "nothing escaped"
        );
        let junk = b"not a tarball";
        assert!(matches!(stage(junk, junk, &releases), Err(Error::BadTarball { .. })));
        nothing_in(&releases);
    }

    #[test]
    fn a_binary_that_reports_something_else_is_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        let other = "f".repeat(40);
        for body in [
            program(59, COMMIT, false),
            program(60, &other, false),
            program(60, COMMIT, true),
            "#!/bin/sh\nexit 1\n".to_owned(),
        ] {
            let bytes = tarball(&[(&format!("{NAME}/lookingglass"), tar::EntryType::Regular, 0o755, &body)]);
            assert_eq!(
                stage(&bytes, &bytes, dir.path()),
                Err(Error::BadBinary(format!("{NAME}.tar.gz"))),
                "{body}"
            );
            nothing_in(dir.path());
        }
    }
}
