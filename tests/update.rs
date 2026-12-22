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

    use lookingglass::releases::{Mark, Releases};
    use lookingglass::update::{self, Error, Source};
    use lookingglass::updater::{self, Found, Mode};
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

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
    /// The top directory of build 60's tarball for this machine.
    fn name() -> String {
        update::tarball(60, update::TARGET)
            .trim_end_matches(".tar.gz")
            .to_owned()
    }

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

    /// The `share/VERSION` that goes with [`program`]'s `binary`: the line it prints.
    fn stamp(binary: &str) -> String {
        binary.split('\'').nth(1).expect("a quoted line").to_owned()
    }

    fn good() -> Vec<u8> {
        let binary = program(60, COMMIT, false);
        tarball(&[
            (&format!("{}/", name()), tar::EntryType::Directory, 0o755, ""),
            (
                &format!("{}/lookingglass", name()),
                tar::EntryType::Regular,
                0o755,
                &binary,
            ),
            (
                &format!("{}/share/VERSION", name()),
                tar::EntryType::Regular,
                0o644,
                &stamp(&binary),
            ),
            (
                &format!("{}/share/page.html", name()),
                tar::EntryType::Regular,
                0o666,
                "page",
            ),
        ])
    }

    /// Publishes `sent` as build 60, with `signed`'s checksum signed by a new key.
    fn publish(signed: &[u8], sent: &[u8]) -> (Server, Source, minisign_verify::PublicKey) {
        let pair = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).expect("a key");
        let digest = Sha256::digest(signed).iter().fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("a string takes it");
            hex
        });
        let sums = format!("{digest}  {}\n", update::tarball(60, update::TARGET));
        let comment = format!("lookingglass build=60 commit={COMMIT}");
        let signature = minisign::sign(Some(&pair.pk), &pair.sk, sums.as_bytes(), Some(&comment), None)
            .expect("a signature")
            .into_string();
        let mut routes = Server::routes(60, &sums, &signature);
        routes.insert(
            format!("/download/build-60/{}", update::tarball(60, update::TARGET)),
            ("200 OK", String::new(), sent.to_vec()),
        );
        let server = Server::start(routes);
        let source = Source::loopback(&server.url).expect("a loopback URL");
        let key = minisign_verify::PublicKey::from_base64(&pair.pk.to_base64()).expect("the key");
        (server, source, key)
    }

    /// [`publish`], then stages the release into `releases`.
    fn stage(signed: &[u8], sent: &[u8], releases: &Path) -> Result<PathBuf, Error> {
        let (_server, source, key) = publish(signed, sent);
        let release = source.latest(&[key], update::TARGET).expect("the release is signed");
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
            Err(Error::BadChecksum(format!("{}.tar.gz", name())))
        );
        nothing_in(dir.path());
    }

    #[test]
    fn links_and_entries_outside_the_release_are_refused() {
        let regular = tar::EntryType::Regular;
        let root = tempfile::tempdir().expect("a directory");
        let releases = root.path().join("releases");
        let absolute = root.path().join("absolute").display().to_string();
        let inside = format!("{}/link", name());
        let climbs = format!("{}/../../escaped", name());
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
            let bytes = tarball(&[(
                &format!("{}/lookingglass", name()),
                tar::EntryType::Regular,
                0o755,
                &body,
            )]);
            assert_eq!(
                stage(&bytes, &bytes, dir.path()),
                Err(Error::BadBinary(format!("{}.tar.gz", name()))),
                "{body}"
            );
            nothing_in(dir.path());
        }
    }

    #[test]
    fn a_release_without_its_own_share_is_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        let binary = program(60, COMMIT, false);
        let program_at = format!("{}/lookingglass", name());
        let stamp_at = format!("{}/share/VERSION", name());
        let regular = tar::EntryType::Regular;
        let without = tarball(&[(&program_at, regular, 0o755, &binary)]);
        let another = tarball(&[
            (&program_at, regular, 0o755, &binary),
            (&stamp_at, regular, 0o644, "build 59"),
        ]);
        for bytes in [without, another] {
            assert_eq!(
                stage(&bytes, &bytes, dir.path()),
                Err(Error::BadShare(format!("{}.tar.gz", name())))
            );
            nothing_in(dir.path());
        }
    }

    #[test]
    fn the_new_releases_own_script_fetches_its_node() {
        let dir = tempfile::tempdir().expect("a directory");
        let lib = dir.path().join("share/lib");
        fs::create_dir_all(&lib).expect("lib");
        let binary = dir.path().join("lookingglass");
        for name in ["util.sh", "versions.sh"] {
            fs::write(lib.join(name), "").expect(name);
        }
        fs::write(lib.join("tools.sh"), "lg_tools_node() { mkdir \"$LG_CACHE/node\"; }\n").expect("tools.sh");
        assert_eq!(update::fetch_node(&binary, dir.path()), Ok(()));
        assert!(dir.path().join("node").is_dir(), "it was given the cache");
        fs::write(
            lib.join("tools.sh"),
            "lg_tools_node() { echo no network >&2; return 1; }\n",
        )
        .expect("tools.sh");
        let error = update::fetch_node(&binary, dir.path()).expect_err("it fails");
        assert!(error.ends_with("could not be installed: no network"), "{error}");
    }

    #[test]
    fn an_applied_release_reads_its_own_features_and_only_its_own_builds() {
        let dir = tempfile::tempdir().expect("a directory");
        let home = dir.path().join("releases/61");
        let feature = home.join("share/features/alpha");
        fs::create_dir_all(&feature).expect("a feature");
        let toml = concat!(
            "name = \"alpha\"\nroute = \"/alpha\"\nbuild = \"./build.sh\"\n",
            "interval = 2\ntitle = \"A\"\nsummary = \"A\"\n",
        );
        fs::write(feature.join("feature.toml"), toml).expect("feature.toml");
        fs::create_dir(dir.path().join("vault")).expect("a vault");
        let conf = format!(
            "ALLOWED_LOGINS=a@example.com\nVAULT_PATH={}\n",
            dir.path().join("vault").display()
        );
        fs::write(dir.path().join("lookingglass.conf"), conf).expect("the config");
        let binary = home.join("lookingglass");
        fs::copy(env!("CARGO_BIN_EXE_lookingglass"), &binary).expect("the binary");
        // The root has no features/ of its own, so finding alpha means share/ was read.
        let run = |args: &[&str]| {
            Command::new(&binary)
                .args(args)
                .env("LG_ROOT", dir.path())
                .env_remove("LG_FEATURES_DIR")
                .env_remove("LG_CONF")
                .env_remove("LG_STATE")
                .output()
                .expect("run it")
        };
        let found = run(&["--json", "debug", "features"]);
        assert!(stdout(&found).contains("\"alpha\""), "{found:?}");
        for stamp in [None, Some("another build\n")] {
            if let Some(stamp) = stamp {
                fs::write(home.join("share/VERSION"), stamp).expect("VERSION");
            }
            let refused = run(&["selfcheck"]);
            assert_eq!(refused.status.code(), Some(1));
            let said = String::from_utf8_lossy(&refused.stderr).into_owned();
            assert!(said.contains("share is not from this build"), "{said}");
        }
        fs::write(home.join("share/VERSION"), run(&["version"]).stdout).expect("VERSION");
        let said = run(&["selfcheck"]);
        assert!(
            !String::from_utf8_lossy(&said.stderr).contains("not from this build"),
            "{said:?}"
        );
    }

    #[test]
    fn a_look_applies_only_a_newer_unmarked_release_and_only_when_told_to() {
        let dir = tempfile::tempdir().expect("a directory");
        let releases = Releases::new(dir.path().join("releases"));
        let (_server, source, key) = publish(&good(), &good());
        let keys = [key];
        let look = |running, mode| updater::look(&source, &keys, running, mode, &releases, |_| Ok(()));
        assert_eq!(look(60, Mode::Apply), Found::Current(60));
        assert_eq!(look(61, Mode::Apply), Found::Current(60), "never backwards");
        assert_eq!(look(59, Mode::Notify), Found::Available(60));
        assert_eq!(look(0, Mode::Apply), Found::Available(60), "a development build stays");
        nothing_in(releases.dir());
        fs::create_dir_all(releases.dir()).expect("releases");
        for mark in [Mark::Tried, Mark::Rejected] {
            releases.mark(60, mark).expect("marked");
            assert_eq!(look(59, Mode::Apply), Found::Held(60));
            releases.unmark(60);
        }
        nothing_in(releases.dir());
        let no_node = updater::look(
            &source,
            &keys,
            59,
            Mode::Apply,
            &releases,
            |_| Err("no Node".to_owned()),
        );
        assert_eq!(no_node, Found::Failed("no Node".to_owned()));
        assert_eq!(look(59, Mode::Apply), Found::Staged(60, releases.binary(60)));
        let other = updater::look(
            &source,
            &update::keys().expect("the committed keys"),
            59,
            Mode::Apply,
            &releases,
            |_| Ok(()),
        );
        assert!(matches!(other, Found::Failed(_)), "signed by another key: {other:?}");
    }

    /// Runs `serve` with `AUTO_UPDATE=mode` and a look every second for `seconds`, and returns its portal.json.
    fn portal_after(server: &Server, mode: &str, until: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let dir = tempfile::tempdir().expect("a directory");
        let root = dir.path();
        for name in ["vault", "features"] {
            fs::create_dir(root.join(name)).expect(name);
        }
        let conf = format!(
            "ALLOWED_LOGINS=a@example.com\nVAULT_PATH={0}/vault\nLISTEN=unix\nSOCKET_PATH={0}/s\nAUTO_UPDATE={mode}\n",
            root.display()
        );
        fs::write(root.join("lookingglass.conf"), conf).expect("the config");
        let mut serve = Command::new(env!("CARGO_BIN_EXE_lookingglass"))
            .arg("serve")
            .env("LG_ROOT", env!("CARGO_MANIFEST_DIR"))
            .env("LG_CONF", root.join("lookingglass.conf"))
            .env("LG_STATE", root.join("state"))
            .env("LG_FEATURES_DIR", root.join("features"))
            .env("LG_RELEASES", root.join("releases"))
            .env("LG_UPDATE_URL", &server.url)
            .env("LG_UPDATE_EVERY", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("serve starts");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let portal = loop {
            thread::sleep(std::time::Duration::from_millis(200));
            let output = Command::new("curl")
                .args(["-s", "-H", "Tailscale-User-Login: a@example.com", "--unix-socket"])
                .arg(root.join("s"))
                .arg("http://x/api/v1/portal.json")
                .output()
                .expect("curl runs");
            let portal = serde_json::from_slice(&output.stdout).unwrap_or(serde_json::Value::Null);
            if until(&portal) || std::time::Instant::now() > deadline {
                break portal;
            }
        };
        serve.kill().expect("killed");
        serve.wait().expect("waited");
        portal
    }

    #[test]
    fn serve_looks_when_told_to_and_makes_no_request_when_off() {
        let server = Server::release(53, SUMS_53, SIG_53);
        let started = std::time::Instant::now();
        let portal = portal_after(&server, "off", |portal| {
            portal.is_object() && started.elapsed() > std::time::Duration::from_secs(3)
        });
        assert_eq!(portal["update"], "off");
        assert!(portal["update_check"].is_null());
        assert!(server.requests.lock().expect("lock").is_empty(), "off asks nobody");

        let portal = portal_after(&server, "notify", |portal| {
            portal["update_check"]["checked_at"].is_string()
        });
        assert_eq!(portal["update"], "notify");
        assert_eq!(portal["update_check"]["latest"], 53, "{portal}");
        let word = portal["update_check"]["state"].as_str().unwrap_or_default().to_owned();
        assert!(["current", "available"].contains(&word.as_str()), "{portal}");
    }
}
