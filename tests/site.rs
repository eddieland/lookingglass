//! The portal's pages from the binary (`debug site`) against the shell's `lg_site_build`, from the same config and
//! the repository's own features and templates: every file must be equal, byte for byte.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod parity {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    /// The files a site build writes.
    const FILES: &[&str] = &[
        "index.html",
        "errors/403.html",
        "errors/404.html",
        "errors/503.html",
        "assets/lg.css",
        "assets/status.js",
        "assets/icon.png",
    ];

    /// Renders the site both ways with `conf` appended to a minimal config, and compares.
    fn same(why: &str, conf: &str) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let root = dir.path();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        fs::create_dir_all(root.join("home")).expect("a directory");
        fs::write(
            root.join("lookingglass.conf"),
            format!(
                "ALLOWED_LOGINS=a@example.com\nSOCKET_PATH={}\n{conf}",
                root.join("s.sock").display()
            ),
        )
        .expect("the config");
        let env = |command: &mut Command, state: &str| {
            command
                .env_clear()
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("HOME", root.join("home"))
                .env("LG_ROOT", repo)
                .env("LG_CONF", root.join("lookingglass.conf"))
                .env("LG_STATE", root.join(state));
        };

        let mut shell = Command::new("sh");
        shell.arg("-c").arg(concat!(
            "set -e; for l in util config features site; do . \"$LG_ROOT/lib/$l.sh\"; done; ",
            "lg_load_config; lg_site_build",
        ));
        env(&mut shell, "sh");
        let shell = shell.output().expect("sh runs");
        assert!(shell.status.success(), "{why}: the shell's build: {shell:?}");

        let mut rust = Command::new(env!("CARGO_BIN_EXE_lookingglass"));
        rust.args(["debug", "site"]);
        env(&mut rust, "rust");
        let rust = rust.output().expect("the binary runs");
        assert!(rust.status.success(), "{why}: the binary's build: {rust:?}");

        for file in FILES {
            let read = |state: &str| fs::read(root.join(state).join("site").join(file)).expect("a page");
            let (want, got) = (read("sh"), read("rust"));
            assert!(
                want == got,
                "{why}: {file} differs\n--- shell\n{}\n--- rust\n{}",
                String::from_utf8_lossy(&want),
                String::from_utf8_lossy(&got)
            );
        }
        for state in ["sh", "rust"] {
            let left: Vec<_> = fs::read_dir(root.join(state))
                .expect("the state directory")
                .filter_map(Result::ok)
                .map(|e| e.file_name())
                .filter(|n| n.to_string_lossy().starts_with("site.tmp"))
                .collect();
            assert!(left.is_empty(), "{why}: {state} left {left:?}");
        }
    }

    #[test]
    fn the_defaults() {
        same("defaults", "");
    }

    #[test]
    fn every_feature_on() {
        same(
            "every feature on",
            "SESSIONS_USERS=agent\nTOFU_DROP_DIR=/nonexistent\nSTATUS_INTERVAL=17\n",
        );
    }

    #[test]
    fn a_title_full_of_what_html_and_sed_care_about() {
        same(
            "a hard title",
            "SITE_TITLE='<b>Tom & \"Jerry\"</b> \\1 | / @LG_CARDS@ @LG_BAR@ $HOME `id`'\n",
        );
    }

    #[test]
    fn an_apostrophe() {
        same("an apostrophe", "SITE_TITLE=\"Eddie's portal\"\n");
    }
}
