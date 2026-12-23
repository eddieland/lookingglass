//! The real templates through the binary: `site` for the portal's pages and `render` for every feature page.
//!
//! Before the templates moved to minijinja, this file held the binary's pages to the shell's token renderer byte
//! for byte (#44). Now the binary is the only renderer, so this holds the pages to what every one of them must be.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod pages {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// Every feature page the builds render, with its route.
    const PAGES: [(&str, &str); 6] = [
        ("features/status/page/index.html", "/status"),
        ("features/sessions/page/index.html", "/sessions"),
        ("features/sessions/page/session.html", "/sessions"),
        ("features/tofu/page/index.html", "/tofu"),
        ("features/tofu/page/run.html", "/tofu"),
        ("features/tofu/page/unconfigured.html", "/tofu"),
    ];

    /// A title with what HTML, the shell and the templates treat specially. (Not an apostrophe: the config takes a
    /// value in one quoted part, and src/render.rs's own tests cover it.)
    const TITLE: &str = r#"Someone & <co> "box" / \ | @LG_BAR@ {{ x }} {% y %}"#;
    const ESCAPED: &str = "Someone &amp; &lt;co&gt; &quot;box&quot; / \\ | @LG_BAR@ {{ x }} {% y %}";

    fn checkout() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    struct Scene {
        dir: tempfile::TempDir,
    }

    impl Scene {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("a temporary directory");
            // Every feature on: tofu is off while TOFU_DROP_DIR is empty.
            fs::write(
                dir.path().join("lookingglass.conf"),
                format!("ALLOWED_LOGINS=a@example.com\nTOFU_DROP_DIR=/tmp/drop\nSITE_TITLE='{TITLE}'\n"),
            )
            .expect("a config");
            Self { dir }
        }

        fn run(&self, args: &[&std::ffi::OsStr]) {
            let output = Command::new(env!("CARGO_BIN_EXE_lookingglass"))
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.dir.path())
                .env("LG_ROOT", checkout())
                .env("LG_CONF", self.dir.path().join("lookingglass.conf"))
                .env("LG_STATE", self.dir.path().join("state"))
                .args(args)
                .output()
                .expect("runs");
            assert!(
                output.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        fn read(&self, path: &Path) -> String {
            fs::read_to_string(self.dir.path().join(path)).expect("a page")
        }
    }

    /// What every rendered page must be.
    fn sound(name: &str, page: &str) {
        for left in ["{{ site_title", "{%", "@LG_", "{{ f.", "{{ status_interval"] {
            let count = page.matches(left).count();
            let in_title = ESCAPED.matches(left).count() * page.matches(ESCAPED).count();
            assert_eq!(
                count, in_title,
                "{name}: '{left}' is left in it, beyond the title:\n{page}"
            );
        }
        assert!(page.contains(ESCAPED), "{name}: the title, escaped:\n{page}");
        assert!(!page.contains("<co>"), "{name}: nothing raw:\n{page}");
        assert!(page.ends_with("</html>\n"), "{name}: the whole page");
    }

    fn features() -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(checkout().join("features"))
            .expect("listed")
            .filter_map(|e| {
                let path = e.ok()?.path();
                if path.join("feature.toml").is_file() {
                    path.file_name()?.to_str().map(str::to_owned)
                } else {
                    None
                }
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_portal_pages() {
        let scene = Scene::new();
        scene.run(&["site".as_ref()]);
        let index = scene.read(Path::new("state/site/index.html"));
        sound("index.html", &index);
        for name in features() {
            assert!(
                index.contains(&format!(r#"data-feature="{name}""#)),
                "a card for {name}"
            );
            assert!(index.contains(&format!(r#"<a href="/{name}"#)), "a bar link for {name}");
        }
        assert!(
            !index.contains("aria-current"),
            "no bar link is current on the landing page"
        );
        for code in ["403", "404", "503"] {
            sound(code, &scene.read(Path::new(&format!("state/site/errors/{code}.html"))));
        }
        let denied = scene.read(Path::new("state/site/errors/403.html"));
        let css = fs::read_to_string(checkout().join("site/assets/lg.css")).expect("the stylesheet");
        assert!(
            denied.contains(&format!("<style>\n{css}    </style>")),
            "the 403 page carries the stylesheet as it is"
        );
        assert!(!denied.contains("<nav"), "and no bar: its visitor may see no feature");
        for asset in ["lg.css", "status.js", "icon.png"] {
            assert_eq!(
                fs::read(scene.dir.path().join("state/site/assets").join(asset)).expect("copied"),
                fs::read(checkout().join("site/assets").join(asset)).expect("read"),
                "{asset} is the source file"
            );
        }
    }

    #[test]
    fn every_feature_page_marks_its_own_link() {
        let scene = Scene::new();
        for (n, (page, route)) in PAGES.iter().enumerate() {
            let out = scene.dir.path().join(format!("{n}.html"));
            scene.run(&[
                "render".as_ref(),
                checkout().join(page).as_os_str(),
                out.as_os_str(),
                "--route".as_ref(),
                route.as_ref(),
            ]);
            let text = fs::read_to_string(&out).expect("a page");
            sound(page, &text);
            assert_eq!(text.matches("aria-current").count(), 1, "{page}: one current link");
            assert!(
                text.contains(&format!(r#"<a href="{route}"#)),
                "{page}: its own link is there"
            );
        }
    }
}
