//! The hammer (design/rust.md, PR 14): `lookingglass serve` hands itself over on SIGHUP, again and again, while
//! clients keep asking, and not one request fails. CI runs it on Linux and macOS. It also covers the refusals: a
//! candidate whose selfcheck fails, and one another account could have written, change nothing.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod hammer {
    use std::fs;
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    const LOGIN: &str = "hammer@example.com";
    /// How many handovers the hammer runs through.
    const HANDOVERS: usize = 5;

    /// A box in a temporary directory: a config, one quick feature and the state directory.
    struct Box_ {
        dir: tempfile::TempDir,
    }

    impl Box_ {
        fn new(listen: &str) -> Self {
            let dir = tempfile::tempdir().expect("a directory");
            let root = dir.path();
            let alpha = root.join("features/alpha");
            fs::create_dir_all(&alpha).expect("the feature's directory");
            fs::create_dir_all(root.join("vault")).expect("a vault");
            fs::write(
                alpha.join("feature.toml"),
                concat!(
                    "name = \"alpha\"\nroute = \"/alpha\"\nbuild = \"./build.sh\"\n",
                    "interval = 2\ntitle = \"Alpha\"\nsummary = \"A stub\"\n",
                ),
            )
            .expect("feature.toml");
            fs::write(
                alpha.join("build.sh"),
                "#!/bin/sh\nset -eu\nmkdir -p \"$1\"\nprintf '<!doctype html><p>alpha</p>\\n' >\"$1/index.html\"\n",
            )
            .expect("build.sh");
            fs::set_permissions(alpha.join("build.sh"), fs::Permissions::from_mode(0o755)).expect("chmod");
            fs::write(
                root.join("lookingglass.conf"),
                format!(
                    "ALLOWED_LOGINS={LOGIN}\nVAULT_PATH={}\n{listen}\n",
                    root.join("vault").display()
                ),
            )
            .expect("the config");
            Self { dir }
        }

        /// A box that listens on a unix socket in its directory.
        fn unix() -> Self {
            let lg = Self::new("LISTEN=unix");
            let conf = lg.root().join("lookingglass.conf");
            let text = fs::read_to_string(&conf).expect("the config");
            let socket = format!("SOCKET_PATH={}\n", lg.socket().display());
            fs::write(&conf, text + &socket).expect("the config");
            lg
        }

        fn root(&self) -> &Path {
            self.dir.path()
        }

        fn state(&self) -> PathBuf {
            self.root().join("state")
        }

        fn socket(&self) -> PathBuf {
            self.root().join("s.sock")
        }

        fn command(&self, args: &[&str]) -> Command {
            let mut command = Command::new(env!("CARGO_BIN_EXE_lookingglass"));
            command
                .args(args)
                .env("LG_ROOT", env!("CARGO_MANIFEST_DIR"))
                .env("LG_CONF", self.root().join("lookingglass.conf"))
                .env("LG_STATE", self.state())
                .env("LG_FEATURES_DIR", self.root().join("features"))
                .env("LG_CACHE", self.root().join("cache"))
                .env("LG_BIN", self.root().join("bin"))
                .env("HOME", self.root())
                .env_remove("LG_RELEASE_BIN")
                .env_remove("LISTEN_FDS")
                .env_remove("LISTEN_PID")
                .stdin(Stdio::null());
            command
        }

        fn serve(&self) -> Child {
            let log = fs::File::create(self.root().join("serve.log")).expect("the log");
            self.command(&["serve"])
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .expect("serve starts")
        }

        fn log(&self) -> String {
            fs::read_to_string(self.root().join("serve.log")).unwrap_or_default()
        }

        /// HUP to `serve`, then the line it writes to `reload.result`.
        fn hup(&self, pid: u32) -> String {
            let result = self.state().join("reload.result");
            let _ignored = fs::remove_file(&result);
            signal("HUP", pid);
            let deadline = Instant::now() + Duration::from_secs(90);
            while Instant::now() < deadline {
                if let Ok(text) = fs::read_to_string(&result)
                    && text.ends_with('\n')
                {
                    return text.trim().to_owned();
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!("no outcome of the handover; the log:\n{}", self.log());
        }
    }

    fn signal(name: &str, pid: u32) {
        let sent = Command::new("kill")
            .args(["-s", name, &pid.to_string()])
            .status()
            .expect("kill runs");
        assert!(sent.success(), "SIG{name} sent");
    }

    /// Where a client connects.
    #[derive(Clone)]
    enum Target {
        Unix(PathBuf),
        Tcp(u16),
    }

    trait Stream: std::io::Read + std::io::Write {}
    impl<T: std::io::Read + std::io::Write> Stream for T {}

    impl Target {
        fn connect(&self) -> std::io::Result<Box<dyn Stream>> {
            let stream: Box<dyn Stream> = match self {
                Self::Unix(socket) => {
                    let stream = UnixStream::connect(socket)?;
                    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
                    Box::new(stream)
                }
                Self::Tcp(port) => {
                    let stream = std::net::TcpStream::connect(("127.0.0.1", *port))?;
                    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
                    Box::new(stream)
                }
            };
            Ok(stream)
        }
    }

    /// One response: its status, and whether the server will close the connection after it. `None` when the
    /// connection ended before a status line came.
    fn response(reader: &mut BufReader<Box<dyn Stream>>) -> Option<(u16, bool)> {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let status = line.split_whitespace().nth(1)?.parse().ok()?;
        let mut length = 0;
        let mut closes = false;
        loop {
            line.clear();
            reader.read_line(&mut line).ok()?;
            let header = line.trim_end();
            if header.is_empty() {
                break;
            }
            let lower = header.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("content-length:") {
                length = value.trim().parse().ok()?;
            }
            if lower.starts_with("connection:") && lower.contains("close") {
                closes = true;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).ok()?;
        Some((status, closes))
    }

    fn request(keep_alive: bool) -> String {
        let connection = if keep_alive { "keep-alive" } else { "close" };
        format!(
            "GET / HTTP/1.1\r\nHost: lookingglass\r\nTailscale-User-Login: {LOGIN}\r\nConnection: {connection}\r\n\r\n"
        )
    }

    /// What the clients counted.
    #[derive(Default)]
    struct Tally {
        answered: AtomicUsize,
        failed: AtomicUsize,
        /// Requests sent again on a new connection because a kept-alive one closed before any answer, as every
        /// HTTP client does for a GET.
        resent: AtomicUsize,
    }

    /// One request per connection until `stop`.
    fn one_shot(target: &Target, stop: &AtomicBool, tally: &Tally) {
        while !stop.load(Ordering::Relaxed) {
            let answered = target.connect().ok().and_then(|mut stream| {
                stream.write_all(request(false).as_bytes()).ok()?;
                response(&mut BufReader::new(stream))
            });
            count(answered.map(|(status, _)| status), tally);
        }
    }

    /// Kept-alive connections until `stop`: a new one when the server closes the last.
    fn keep_alive(target: &Target, stop: &AtomicBool, tally: &Tally) {
        let mut reader: Option<BufReader<Box<dyn Stream>>> = None;
        while !stop.load(Ordering::Relaxed) {
            let reused = reader.is_some();
            if reader.is_none() {
                reader = target.connect().ok().map(BufReader::new);
            }
            let Some(open) = reader.as_mut() else {
                count(None, tally);
                continue;
            };
            let sent = open.get_mut().write_all(request(true).as_bytes()).is_ok();
            match response(open).filter(|_| sent) {
                Some((status, closes)) => {
                    count(Some(status), tally);
                    if closes {
                        reader = None;
                    }
                }
                None if reused => {
                    // Closed by the server between two requests: send it again on a new connection.
                    tally.resent.fetch_add(1, Ordering::Relaxed);
                    reader = None;
                }
                None => {
                    count(None, tally);
                    reader = None;
                }
            }
        }
    }

    fn count(status: Option<u16>, tally: &Tally) {
        if status == Some(200) {
            tally.answered.fetch_add(1, Ordering::Relaxed);
        } else {
            tally.failed.fetch_add(1, Ordering::Relaxed);
            eprintln!("a request failed: {status:?}");
        }
    }

    fn wait_for_answers(target: &Target, lg: &Box_) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if target
                .connect()
                .ok()
                .and_then(|mut stream| {
                    stream.write_all(request(false).as_bytes()).ok()?;
                    response(&mut BufReader::new(stream))
                })
                .is_some_and(|(status, _)| status == 200)
            {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        panic!("serve never answered; the log:\n{}", lg.log());
    }

    fn stop(mut serve: Child, lg: &Box_) {
        signal("TERM", serve.id());
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = serve.try_wait().expect("waited") {
                assert!(status.success(), "TERM is a clean stop; the log:\n{}", lg.log());
                return;
            }
            assert!(Instant::now() < deadline, "serve stops on TERM; the log:\n{}", lg.log());
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn hammer(lg: &Box_, target: &Target) {
        let serve = lg.serve();
        let pid = serve.id();
        wait_for_answers(target, lg);

        let stop_clients = Arc::new(AtomicBool::new(false));
        let tally = Arc::new(Tally::default());
        let clients: Vec<_> = (0..4)
            .map(|n| {
                let (target, stop_clients, tally) = (target.clone(), Arc::clone(&stop_clients), Arc::clone(&tally));
                thread::spawn(move || {
                    if n % 2 == 0 {
                        one_shot(&target, &stop_clients, &tally);
                    } else {
                        keep_alive(&target, &stop_clients, &tally);
                    }
                })
            })
            .collect();
        thread::sleep(Duration::from_millis(500));
        for n in 1..=HANDOVERS {
            let outcome = lg.hup(pid);
            assert!(
                outcome.starts_with("ok "),
                "handover {n} is done, not {outcome:?}; the log:\n{}",
                lg.log()
            );
            thread::sleep(Duration::from_millis(300));
        }
        stop_clients.store(true, Ordering::Relaxed);
        for client in clients {
            client.join().expect("a client ends");
        }
        let (answered, failed) = (
            tally.answered.load(Ordering::Relaxed),
            tally.failed.load(Ordering::Relaxed),
        );
        eprintln!(
            "{answered} answered, {failed} failed, {} sent again, over {HANDOVERS} handovers",
            tally.resent.load(Ordering::Relaxed)
        );
        assert_eq!(failed, 0, "not one request fails; the log:\n{}", lg.log());
        assert!(answered > 100, "the clients kept asking ({answered})");

        let log = lg.log();
        assert_eq!(
            log.matches("handover done").count(),
            HANDOVERS,
            "each handover is logged"
        );
        assert_eq!(
            fs::read_to_string(lg.state().join("serve.pid"))
                .expect("serve.pid")
                .trim(),
            pid.to_string(),
            "the pid launchd watches is the same"
        );
        stop(serve, lg);
    }

    #[test]
    fn handovers_on_a_unix_socket_lose_no_request() {
        let lg = Box_::unix();
        hammer(&lg, &Target::Unix(lg.socket()));
        assert!(!lg.socket().exists(), "the socket is removed on stop");
    }

    #[test]
    fn handovers_on_tcp_lose_no_request() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port")
            .port();
        let lg = Box_::new(&format!("LISTEN=tcp\nPORT={port}"));
        hammer(&lg, &Target::Tcp(port));
    }

    #[test]
    fn a_candidate_that_fails_or_that_others_could_write_changes_nothing() {
        let lg = Box_::unix();
        let target = Target::Unix(lg.socket());
        let serve = lg.serve();
        let pid = serve.id();
        wait_for_answers(&target, &lg);

        let bad = lg.root().join("bad");
        fs::write(
            &bad,
            "#!/bin/sh\necho 'FAIL  / answers an allowed login (200; got 500)'\nexit 1\n",
        )
        .expect("bad");
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o755)).expect("chmod");
        fs::write(lg.state().join("reload.candidate"), format!("{}\n", bad.display())).expect("named");
        let outcome = lg.hup(pid);
        assert!(outcome.starts_with("refused"), "a failed selfcheck refuses: {outcome}");
        assert!(outcome.contains("got 500"), "and says why: {outcome}");
        wait_for_answers(&target, &lg);

        fs::set_permissions(&bad, fs::Permissions::from_mode(0o777)).expect("chmod");
        fs::write(lg.state().join("reload.candidate"), format!("{}\n", bad.display())).expect("named");
        let outcome = lg.hup(pid);
        assert!(
            outcome.contains("writable by no one else"),
            "a candidate others could write: {outcome}"
        );

        let outcome = lg.hup(pid);
        assert!(
            outcome.starts_with("ok "),
            "with no candidate named, it hands over to itself: {outcome}"
        );
        wait_for_answers(&target, &lg);

        let reload = lg.command(&["reload"]).output().expect("reload runs");
        let said = String::from_utf8_lossy(&reload.stdout);
        assert!(
            reload.status.success(),
            "reload hands over: {said}{}",
            String::from_utf8_lossy(&reload.stderr)
        );
        assert!(said.contains(&format!("handing serve (pid {pid}) over to")), "{said}");
        assert!(
            said.lines().last().is_some_and(|line| line.starts_with("ok ")),
            "{said}"
        );
        wait_for_answers(&target, &lg);
        stop(serve, &lg);

        let reload = lg.command(&["reload"]).output().expect("reload runs");
        assert!(!reload.status.success(), "with serve stopped, reload fails");
        assert!(
            String::from_utf8_lossy(&reload.stderr).contains("serve is not running"),
            "and says so"
        );
    }

    #[test]
    fn selfcheck_passes_with_the_live_config() {
        let lg = Box_::unix();
        fs::create_dir_all(lg.state()).expect("the state directory");
        fs::set_permissions(lg.state(), fs::Permissions::from_mode(0o700)).expect("chmod");
        // The portal's pages, as serve renders them at its start.
        let site = lg.command(&["site"]).output().expect("site runs");
        assert!(site.status.success(), "{}", String::from_utf8_lossy(&site.stderr));
        let output = lg.command(&["selfcheck"]).output().expect("selfcheck runs");
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "selfcheck passes:\n{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            said.contains("ok    / refuses a doubled login header (403; got 403)"),
            "{said}"
        );
        assert!(said.contains("ok    /alpha/ answers"), "{said}");
        assert!(said.ends_with("selfcheck: 7 ok, 0 FAIL\n"), "{said}");
        let left: Vec<_> = fs::read_dir(lg.state())
            .expect("the state directory")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("selfcheck."))
            .collect();
        assert!(left.is_empty(), "its private socket is removed");
    }

    /// A box whose applied releases become current after `settle` seconds.
    fn serve_settling(lg: &Box_, settle: &str) -> Child {
        let log = fs::File::create(lg.root().join("serve.log")).expect("the log");
        lg.command(&["serve"])
            .env("LG_SETTLE", settle)
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("serve starts")
    }

    /// Makes this binary the applied release `build` of the box, as `update apply` leaves one.
    fn release(lg: &Box_, build: u64) -> PathBuf {
        let home = lg.root().join("releases").join(build.to_string());
        fs::create_dir_all(home.join("share")).expect("the release");
        let binary = home.join("lookingglass");
        fs::copy(env!("CARGO_BIN_EXE_lookingglass"), &binary).expect("the binary");
        let version = lg.command(&["version"]).output().expect("version runs");
        fs::write(home.join("share/VERSION"), version.stdout).expect("VERSION");
        let copied = Command::new("cp")
            .arg("-R")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("site"))
            .arg(home.join("share/site"))
            .status()
            .expect("cp runs");
        assert!(copied.success());
        binary
    }

    fn name_candidate(lg: &Box_, binary: &Path) {
        fs::write(lg.state().join("reload.candidate"), format!("{}\n", binary.display())).expect("named");
    }

    fn current(lg: &Box_) -> Option<PathBuf> {
        fs::read_link(lg.root().join("releases/current")).ok()
    }

    fn wait_for_current(lg: &Box_, build: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while current(lg) != Some(PathBuf::from(build)) {
            assert!(
                Instant::now() < deadline,
                "{build} becomes current; the log:\n{}",
                lg.log()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The pinned release's build, from lib/versions.sh, and where the box has its binary.
    fn pinned(lg: &Box_) -> (String, PathBuf) {
        let versions = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("lib/versions.sh"));
        let versions = versions.expect("versions.sh");
        let build = versions
            .lines()
            .find_map(|line| line.strip_prefix("LG_RELEASE_BUILD="))
            .expect("the pin");
        let name = format!("lookingglass-{build}-{}", lookingglass::update::TARGET);
        (
            build.to_owned(),
            lg.root().join("cache/release").join(name).join("lookingglass"),
        )
    }

    // The builds are far above any pin, which these tests read from the checkout.
    #[test]
    fn an_applied_release_becomes_current_and_can_be_rolled_back_to_the_pin() {
        let lg = Box_::unix();
        let target = Target::Unix(lg.socket());
        let serve = serve_settling(&lg, "1");
        let pid = serve.id();
        wait_for_answers(&target, &lg);

        for build in ["900001", "900002"] {
            let binary = release(&lg, build.parse().expect("a number"));
            name_candidate(&lg, &binary);
            let outcome = lg.hup(pid);
            assert!(outcome.starts_with("ok "), "{outcome}; the log:\n{}", lg.log());
            wait_for_current(&lg, build);
            assert!(!lg.root().join(format!("releases/{build}.tried")).exists());
        }

        let rollback = || {
            let output = lg.command(&["update", "rollback"]).output().expect("it runs");
            let said = [output.stdout, output.stderr].concat();
            (output.status.success(), String::from_utf8_lossy(&said).into_owned())
        };
        let (done, said) = rollback();
        assert!(done, "{said}; the log:\n{}", lg.log());
        assert!(
            said.contains("build 900002 is rejected; going back to build 900001"),
            "{said}"
        );
        assert_eq!(current(&lg), Some(PathBuf::from("900001")));
        assert!(lg.root().join("releases/900002.rejected").exists());
        wait_for_answers(&target, &lg);

        let (done, said) = rollback();
        assert!(!done && said.contains("the pinned one, is not installed"), "{said}");
        assert_eq!(current(&lg), Some(PathBuf::from("900001")), "nothing changed");

        let (pin, binary) = pinned(&lg);
        fs::create_dir_all(binary.parent().expect("its directory")).expect("the cache");
        fs::copy(env!("CARGO_BIN_EXE_lookingglass"), &binary).expect("the pinned binary");
        let (done, said) = rollback();
        assert!(done && said.contains(&format!("going back to build {pin}")), "{said}");
        assert_eq!(current(&lg), None, "the shim starts the pinned release");
        wait_for_answers(&target, &lg);

        let (done, said) = rollback();
        assert!(!done && said.contains("nothing to roll back"), "{said}");
        stop(serve, &lg);
    }

    #[test]
    fn a_release_that_dies_at_once_is_marked_and_never_current() {
        let lg = Box_::unix();
        let target = Target::Unix(lg.socket());
        let mut serve = serve_settling(&lg, "1");
        wait_for_answers(&target, &lg);
        let binary = release(&lg, 900_001);
        fs::write(&binary, "#!/bin/sh\n[ \"$1\" = selfcheck ]\n").expect("a release that crashes");
        name_candidate(&lg, &binary);
        signal("HUP", serve.id());
        assert!(!serve.wait().expect("waited").success());
        assert!(lg.root().join("releases/900001.tried").exists());
        assert_eq!(current(&lg), None);
    }

    #[test]
    fn a_stop_before_a_release_is_current_does_not_count_against_it() {
        let lg = Box_::unix();
        let target = Target::Unix(lg.socket());
        let serve = serve_settling(&lg, "600");
        wait_for_answers(&target, &lg);
        name_candidate(&lg, &release(&lg, 900_001));
        let outcome = lg.hup(serve.id());
        assert!(outcome.starts_with("ok "), "{outcome}; the log:\n{}", lg.log());
        let marker = lg.root().join("releases/900001.tried");
        assert!(marker.exists(), "it is on trial");
        stop(serve, &lg);
        assert!(!marker.exists());
        assert_eq!(current(&lg), None);
    }

    #[test]
    fn serve_rotates_its_own_log_and_a_handover_keeps_the_new_one() {
        let lg = Box_::unix();
        let target = Target::Unix(lg.socket());
        let file = lg.root().join("lookingglass.log");
        fs::write(&file, "x".repeat(4000) + "\n").expect("a large log");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("chmod");
        let open = || fs::OpenOptions::new().append(true).open(&file).expect("the log");
        // As launchd starts it: both streams on the one file.
        let serve = lg
            .command(&["serve"])
            .env("LG_SERVICE_KIND", "launchd")
            .env("LG_LOG_DIR", lg.root())
            .env("LG_LOG_MAX", "4000")
            .stdout(open())
            .stderr(open())
            .spawn()
            .expect("serve starts");
        wait_for_answers(&target, &lg);
        let old = lg.root().join("lookingglass.log.1");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !old.exists() {
            assert!(Instant::now() < deadline, "it is rotated");
            thread::sleep(Duration::from_millis(50));
        }
        assert!(fs::read_to_string(&old).expect("the old log").starts_with("xxxx"));
        let outcome = lg.hup(serve.id());
        assert!(outcome.starts_with("ok "), "{outcome}");
        let text = fs::read_to_string(&file).expect("the new log");
        assert!(text.contains("the log was over its size"), "{text}");
        assert!(text.contains("handover done"), "after the exec too: {text}");
        assert!(text.contains("\"status\":200"), "and the access log: {text}");
        for path in [&file, &old] {
            let mode = fs::metadata(path).expect("a log").permissions().mode();
            assert_eq!(mode & 0o077, 0, "{} is private", path.display());
        }
        stop(serve, &lg);
    }

    #[test]
    fn a_serve_run_by_hand_leaves_the_services_log_alone() {
        let lg = Box_::unix();
        let file = lg.root().join("lookingglass.log");
        fs::write(&file, "x".repeat(4000) + "\n").expect("another's log");
        let serve = lg
            .command(&["serve"])
            .env("LG_SERVICE_KIND", "launchd")
            .env("LG_LOG_DIR", lg.root())
            .env("LG_LOG_MAX", "10")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("serve starts");
        wait_for_answers(&Target::Unix(lg.socket()), &lg);
        thread::sleep(Duration::from_millis(500));
        stop(serve, &lg);
        assert_eq!(fs::metadata(&file).expect("still there").len(), 4001);
        assert!(!lg.root().join("lookingglass.log.1").exists());
    }

    /// A box whose updates are watched with little patience, as `serve_settling`.
    fn serve_watched(lg: &Box_, settle: &str) -> Child {
        let log = fs::File::create(lg.root().join("serve.log")).expect("the log");
        lg.command(&["serve"])
            .env("LG_SETTLE", settle)
            .env("LG_WATCH_PATIENCE", "2")
            .stdout(Stdio::null())
            .stderr(log)
            // A group of its own, as under launchd: one test stops it with SIGSTOP, which must not touch the group
            // that the test runner, or a CI job, runs in.
            .process_group(0)
            .spawn()
            .expect("serve starts")
    }

    /// Whether a watcher of this box's releases runs.
    fn watched(lg: &Box_) -> bool {
        let ps = Command::new("ps")
            .args(["-A", "-o", "args="])
            .output()
            .expect("ps runs");
        String::from_utf8_lossy(&ps.stdout)
            .lines()
            .any(|line| line.contains("watch-update") && line.contains(&lg.root().display().to_string()))
    }

    fn gone_within(serve: &mut Child, seconds: u64, lg: &Box_) -> std::process::ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            if let Some(status) = serve.try_wait().expect("waited") {
                return status;
            }
            assert!(Instant::now() < deadline, "it is stopped; the log:\n{}", lg.log());
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_release_that_freezes_at_once_is_killed_and_rejected() {
        let lg = Box_::unix();
        let mut serve = serve_watched(&lg, "600");
        wait_for_answers(&Target::Unix(lg.socket()), &lg);
        let binary = release(&lg, 900_001);
        // Passes its selfcheck, then never answers.
        fs::write(
            &binary,
            "#!/bin/sh\n[ \"$1\" = serve ] || exit 0\nwhile :; do sleep 1; done\n",
        )
        .expect("a release that freezes");
        name_candidate(&lg, &binary);
        signal("HUP", serve.id());
        let status = gone_within(&mut serve, 30, &lg);
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9),
            "{}",
            lg.log()
        );
        assert!(lg.root().join("releases/900001.rejected").exists());
        assert_eq!(current(&lg), None, "a restart starts the version before it");
        assert!(lg.log().contains("build 900001 has not answered for"), "{}", lg.log());
        // What the service manager does next.
        let serve = lg.serve();
        wait_for_answers(&Target::Unix(lg.socket()), &lg);
        stop(serve, &lg);
    }

    #[test]
    fn a_release_that_freezes_after_its_probe_is_killed_too() {
        let lg = Box_::unix();
        let mut serve = serve_watched(&lg, "600");
        wait_for_answers(&Target::Unix(lg.socket()), &lg);
        name_candidate(&lg, &release(&lg, 900_001));
        let outcome = lg.hup(serve.id());
        assert!(outcome.starts_with("ok "), "{outcome}; the log:\n{}", lg.log());
        thread::sleep(Duration::from_secs(4));
        assert!(
            serve.try_wait().expect("waited").is_none(),
            "a healthy one is left alone; the log:\n{}",
            lg.log()
        );
        assert!(watched(&lg), "and still watched");
        signal("STOP", serve.id());
        // A request to a stopped process takes its full 5 s to fail, three times.
        gone_within(&mut serve, 40, &lg);
        assert!(lg.root().join("releases/900001.rejected").exists());
    }

    #[test]
    fn the_watch_ends_when_the_release_is_current_or_the_service_stops() {
        let lg = Box_::unix();
        let serve = serve_watched(&lg, "1");
        wait_for_answers(&Target::Unix(lg.socket()), &lg);
        name_candidate(&lg, &release(&lg, 900_001));
        assert!(lg.hup(serve.id()).starts_with("ok "));
        wait_for_current(&lg, "900001");
        let ends = |what: &str| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while watched(&lg) {
                assert!(Instant::now() < deadline, "{what}");
                thread::sleep(Duration::from_millis(100));
            }
        };
        ends("the watch ends once it is current");
        // The next one is stopped while it is on trial.
        name_candidate(&lg, &release(&lg, 900_002));
        assert!(lg.hup(serve.id()).starts_with("ok "));
        stop(serve, &lg);
        ends("the watch ends with the service");
        assert!(!lg.root().join("releases/900002.rejected").exists());
    }
}
