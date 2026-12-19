//! `status` and `logs` from the Rust binary against the shell's, run the same way, with the same fake service
//! managers as `tests/ops.sh`: standard output, standard error and the exit code must be equal, byte for byte.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod parity {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    /// launchctl as tests/ops.sh fakes it: `loaded`, `daemon` and `job-state` in `$FAKE_DIR` decide what it says.
    const LAUNCHCTL: &str = r#"#!/bin/sh
d=$FAKE_DIR
case $1 in
    print)
        case $2 in
            system/*)
                [ -f "$d/daemon" ] || exit 113
                printf '%s = {\n\tstate = running\n\tpid = 77\n}\n' "$2"
                ;;
            */*/*)
                [ -f "$d/loaded" ] || exit 113
                state=$(cat "$d/job-state" 2>/dev/null || echo running)
        printf '%s = {\n\tstate = %s\n\tpid = 4242\n}\n' "$2" "$state"
                ;;
        esac
        exit 0
        ;;
esac
exit 64
"#;

    /// systemctl: `active` holds what `is-active` says, `mainpid` the pid.
    const SYSTEMCTL: &str = r#"#!/bin/sh
d=$FAKE_DIR
[ "$1" = --user ] && shift
case $1 in
    is-active)
        s=$(cat "$d/active" 2>/dev/null || echo inactive)
        echo "$s"
        [ "$s" = active ]
        ;;
    show) echo "MainPID=$(cat "$d/mainpid" 2>/dev/null || echo 0)" ;;
    *) exit 64 ;;
esac
"#;

    /// journalctl: prints its arguments, so both implementations are seen to ask for the same lines.
    const JOURNALCTL: &str = "#!/bin/sh\necho \"journal: $*\"\n";

    struct Scene {
        dir: tempfile::TempDir,
    }

    impl Scene {
        fn new(conf: &str) -> Self {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let root = dir.path();
            for (name, body) in [
                ("launchctl", LAUNCHCTL),
                ("systemctl", SYSTEMCTL),
                ("journalctl", JOURNALCTL),
            ] {
                let path = root.join(name);
                fs::write(&path, body).expect("a fake tool");
                Command::new("chmod")
                    .arg("755")
                    .arg(&path)
                    .status()
                    .expect("chmod runs");
            }
            for sub in ["fake", "state/build", "agents", "logs", "home"] {
                fs::create_dir_all(root.join(sub)).expect("a directory");
            }
            let sock = root.join("s.sock");
            fs::write(
                root.join("lookingglass.conf"),
                format!(
                    "ALLOWED_LOGINS=a@example.com\nSOCKET_PATH={}\nPORT=18484\n{conf}",
                    sock.display()
                ),
            )
            .expect("the config");
            Self { dir }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.dir.path().join(rel)
        }

        fn touch(&self, rel: &str, text: &str) {
            fs::write(self.path(rel), text).expect("written");
        }

        fn remove(&self, rel: &str) {
            drop(fs::remove_file(self.path(rel)));
        }

        /// Runs `lookingglass <args>` as the shell (`sh`) or the binary (`rust`).
        fn run(&self, implementation: &str, kind: &str, args: &[&str]) -> Output {
            let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
            let mut command = if implementation == "sh" {
                Command::new(repo.join("lookingglass"))
            } else {
                Command::new(env!("CARGO_BIN_EXE_lookingglass"))
            };
            // The environment is cleared first: LG_IMPL=sh, set after, is what keeps the shim from routing a
            // ported command to the pinned binary, which would compare the binary with itself.
            command.env_clear();
            if implementation == "sh" {
                command.env("LG_IMPL", "sh");
            }
            command
                .args(args)
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("HOME", self.path("home"))
                .env("LG_ROOT", repo)
                .env("LG_CONF", self.path("lookingglass.conf"))
                .env("LG_STATE", self.path("state"))
                .env("LG_SERVICE_KIND", kind)
                .env("LG_SERVICE_DIR", self.path("agents"))
                .env("LG_LOG_DIR", self.path("logs"))
                .env("LG_LAUNCHCTL", self.path("launchctl"))
                .env("LG_SYSTEMCTL", self.path("systemctl"))
                .env("LG_JOURNALCTL", self.path("journalctl"))
                .env("FAKE_DIR", self.path("fake"))
                .output()
                .expect("lookingglass runs")
        }

        /// Both implementations, compared; returns the shell's standard output.
        fn same(&self, what: &str, kind: &str, args: &[&str]) -> String {
            let shell = self.run("sh", kind, args);
            let rust = self.run("rust", kind, args);
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            assert_eq!(text(&rust.stdout), text(&shell.stdout), "{what}: standard output");
            assert_eq!(text(&rust.stderr), text(&shell.stderr), "{what}: standard error");
            assert_eq!(rust.status.code(), shell.status.code(), "{what}: exit code");
            text(&shell.stdout)
        }
    }

    #[test]
    fn status_matches_the_shell_under_launchd() {
        let scene = Scene::new("");
        let out = scene.same("not installed", "launchd", &["status"]);
        assert!(out.starts_with("service    not-installed\n"), "{out}");

        scene.touch("agents/dev.eddie.lookingglass.plist", "");
        scene.touch(
            "state/build/notes.state",
            "state=ok\nattempted_at=2026-12-18T14:00:00Z\nbuilt_at=2026-12-18T14:00:00Z\ncount=7\ncount_unit=pages\n",
        );
        scene.touch(
            "state/build/status.state",
            "state=fail\nattempted_at=2026-12-18T14:05:00Z\nbuilt_at=\ncount=\ncount_unit=\nreason=timeout\n",
        );
        scene.touch(
            "state/build/sessions.state",
            "state=odd\nbuilt_at=2026-12-18T13:00:00Z\ncount=3\n",
        );
        let out = scene.same("not loaded, with builds", "launchd", &["status"]);
        assert!(
            out.contains("notes      ok last good build 2026-12-18T14:00:00Z, 7 pages\n"),
            "{out}"
        );
        assert!(
            out.contains("sessions   unknown last good build 2026-12-18T13:00:00Z, 3 \n"),
            "{out}"
        );

        scene.touch("fake/loaded", "");
        scene.touch("state/listen", "tcp\n");
        let out = scene.same("running, tcp", "launchd", &["status"]);
        assert!(
            out.starts_with("service    running (pid 4242)\ntransport  tcp 127.0.0.1:18484\n"),
            "{out}"
        );

        scene.touch("fake/job-state", "waiting");
        scene.same("loaded and waiting", "launchd", &["status"]);

        scene.remove("fake/loaded");
        scene.touch("fake/daemon", "");
        let out = scene.same("the LaunchDaemon variant", "launchd", &["status"]);
        assert!(out.starts_with("service    running (pid 77)\n"), "{out}");
    }

    #[test]
    fn status_matches_the_shell_under_systemd_and_without_a_service_manager() {
        let scene = Scene::new("LISTEN=unix\nTOFU_DROP_DIR=/nonexistent\n");
        scene.same("no unit", "systemd", &["status"]);
        scene.touch("agents/lookingglass.service", "");
        scene.same("not loaded", "systemd", &["status"]);
        for (active, pid) in [("active", "321"), ("active", "0"), ("failed", "0"), ("activating", "0")] {
            scene.touch("fake/active", active);
            scene.touch("fake/mainpid", pid);
            scene.same(&format!("{active} {pid}"), "systemd", &["status"]);
        }
        let out = scene.same("no service manager", "Plan9", &["status"]);
        assert!(out.starts_with("service    unsupported\n"), "{out}");
        assert!(
            out.contains("\ntofu       not built yet\n"),
            "tofu is on with a drop directory: {out}"
        );
    }

    #[test]
    fn a_broken_config_stops_status_alike() {
        let scene = Scene::new("PORT=0\n");
        let shell = scene.run("sh", "launchd", &["status"]);
        let rust = scene.run("rust", "launchd", &["status"]);
        assert_eq!(rust.status.code(), shell.status.code(), "the exit code");
        assert_eq!(
            String::from_utf8_lossy(&rust.stderr),
            String::from_utf8_lossy(&shell.stderr),
            "the shell core's message"
        );
    }

    #[test]
    fn logs_matches_the_shell() {
        let scene = Scene::new("");
        scene.same("no log yet", "launchd", &["logs"]);
        let lines = (1..=150).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n") + "\n";
        scene.touch("logs/lookingglass.log", &lines);
        let out = scene.same("the last 100 lines", "launchd", &["logs"]);
        assert!(out.starts_with("line 51\n") && out.ends_with("line 150\n"), "{out}");
        scene.touch("logs/lookingglass.log", "one line, no newline");
        scene.same("a log without a final newline", "launchd", &["logs"]);
        scene.same("journalctl", "systemd", &["logs"]);
        scene.same("no service manager", "Plan9", &["logs"]);
        // A broken config does not stop logs.
        scene.touch("lookingglass.conf", "PORT=0\n");
        scene.same("a broken config", "launchd", &["logs"]);
    }
}
