//! The binary's page render against the shell's (`lib/site.sh`), byte for byte, before the shell's token templates
//! are converted (design/live.md, "The pages").
//!
//! The binary renders a copy of `site/` whose templates have each `@LG_…@` token replaced by its minijinja
//! equivalent; the shell renders the templates as they are. Every portal page and every feature page must match.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod parity {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// Each token, and what the converted templates say instead.
    const TOKENS: [(&str, &str); 5] = [
        ("@LG_SITE_TITLE@", "{{ site_title }}"),
        ("@LG_STATUS_INTERVAL@", "{{ status_interval }}"),
        ("@LG_BAR@", r#"{% include "bar.html" %}"#),
        ("@LG_CARDS@", r#"{% include "cards.html" %}"#),
        ("@LG_INLINE_STYLE@", r#"{% include "style.html" %}"#),
    ];

    /// Every feature page the builds render, with its route.
    const PAGES: [(&str, &str); 6] = [
        ("features/status/page/index.html", "/status"),
        ("features/sessions/page/index.html", "/sessions"),
        ("features/sessions/page/session.html", "/sessions"),
        ("features/tofu/page/index.html", "/tofu"),
        ("features/tofu/page/run.html", "/tofu"),
        ("features/tofu/page/unconfigured.html", "/tofu"),
    ];

    /// The portal's own pages, as both builds write them under `<state>/site`.
    const SITE: [&str; 7] = [
        "index.html",
        "errors/403.html",
        "errors/404.html",
        "errors/503.html",
        "assets/lg.css",
        "assets/status.js",
        "assets/icon.png",
    ];

    fn checkout() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn convert(text: &str) -> String {
        TOKENS
            .iter()
            .fold(text.to_owned(), |text, (token, jinja)| text.replace(token, jinja))
    }

    /// A copy of `site/` with its templates converted, and the feature pages converted beside it.
    fn converted_root(dir: &Path) -> PathBuf {
        let root = dir.join("root");
        let from = checkout().join("site");
        for sub in ["assets", "templates"] {
            fs::create_dir_all(root.join("site").join(sub)).expect("a directory");
            for entry in fs::read_dir(from.join(sub)).expect("listed") {
                let path = entry.expect("an entry").path();
                let to = root.join("site").join(sub).join(path.file_name().expect("a name"));
                if sub == "templates" {
                    fs::write(&to, convert(&fs::read_to_string(&path).expect("read"))).expect("written");
                } else {
                    fs::copy(&path, &to).expect("copied");
                }
            }
        }
        for (page, _) in PAGES {
            let to = root.join(page);
            fs::create_dir_all(to.parent().expect("a parent")).expect("a directory");
            let text = fs::read_to_string(checkout().join(page)).expect("read");
            fs::write(&to, convert(&text)).expect("written");
        }
        root
    }

    struct Scene {
        dir: tempfile::TempDir,
        conf: PathBuf,
    }

    impl Scene {
        fn new(conf: &str) -> Self {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let path = dir.path().join("lookingglass.conf");
            fs::write(&path, format!("ALLOWED_LOGINS=a@example.com\n{conf}")).expect("a config");
            Self { dir, conf: path }
        }

        fn command(&self, program: &Path, root: &Path, state: &str) -> Command {
            let mut command = Command::new(program);
            command
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.dir.path())
                .env("LG_ROOT", root)
                .env("LG_CONF", &self.conf)
                .env("LG_STATE", self.dir.path().join(state))
                .env("LG_FEATURES_DIR", checkout().join("features"));
            command
        }

        fn shell(&self, script: &str) -> Command {
            let mut command = self.command(Path::new("sh"), &checkout(), "sh-state");
            command.arg("-c").arg(format!(
                "for l in util config features site; do . \"$LG_ROOT/lib/$l.sh\"; done; lg_load_config; {script}"
            ));
            command
        }

        fn rust(&self, root: &Path) -> Command {
            self.command(Path::new(env!("CARGO_BIN_EXE_lookingglass")), root, "rust-state")
        }

        fn check(&self) {
            let root = converted_root(self.dir.path());
            let ran = |mut command: Command, what: &str| {
                let output = command.output().expect("runs");
                assert!(
                    output.status.success(),
                    "{what}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            };
            ran(self.shell("lg_site_build"), "the shell's site");
            let mut site = self.rust(&root);
            site.arg("site");
            ran(site, "the binary's site");
            for file in SITE {
                let read = |state: &str| fs::read(self.dir.path().join(state).join("site").join(file)).expect(file);
                assert!(
                    read("sh-state") == read("rust-state"),
                    "{file} differs:\n--- shell\n{}\n--- binary\n{}",
                    String::from_utf8_lossy(&read("sh-state")),
                    String::from_utf8_lossy(&read("rust-state"))
                );
            }
            for (n, (page, route)) in PAGES.iter().enumerate() {
                let sh_out = self.dir.path().join(format!("sh-{n}.html"));
                let rust_out = self.dir.path().join(format!("rust-{n}.html"));
                let mut shell = self.shell("lg_site_render \"$0\" \"$1\" \"$2\"");
                shell.arg(checkout().join(page)).arg(&sh_out).arg(route);
                ran(shell, page);
                let mut rust = self.rust(&root);
                rust.arg("render")
                    .arg(root.join(page))
                    .arg(&rust_out)
                    .arg("--route")
                    .arg(route);
                ran(rust, page);
                let (a, b) = (
                    fs::read_to_string(&sh_out).expect("read"),
                    fs::read_to_string(&rust_out).expect("read"),
                );
                assert!(a == b, "{page} differs:\n--- shell\n{a}\n--- binary\n{b}");
            }
        }
    }

    #[test]
    fn the_defaults() {
        Scene::new("").check();
    }

    #[test]
    fn every_feature_on_and_an_interval() {
        Scene::new("TOFU_DROP_DIR=/tmp/tofu-drop\nSTATUS_INTERVAL=45\n").check();
    }

    #[test]
    fn a_title_with_every_character_html_and_the_shell_care_about() {
        Scene::new("SITE_TITLE='Eddie & <co> \"box\" / \\\\ | @LG_BAR@ {{ x }} {% y %}'\n").check();
    }

    #[test]
    fn an_apostrophe() {
        Scene::new("SITE_TITLE=\"Eddie's box\"\n").check();
    }
}
