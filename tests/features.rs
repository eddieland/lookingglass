//! Each `feature.toml`, as the Rust loader resolves it, against the shell manifest beside it, as the shell core
//! sources it with the environment `lg_load_config` exports. The two must agree until the manifests go (PR 18 of
//! design/rust.md). Only this test runs `sh` on a manifest: the loader itself never runs shell.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod parity {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use lookingglass::config::check_text;
    use lookingglass::feature::discover;

    /// The config texts the features are resolved under: the defaults, then the edges of each interval rule (empty,
    /// not a number, a leading zero, under the minimum) and the key that turns /tofu on.
    const SCENES: &[&str] = &[
        "",
        "NOTES_INTERVAL=1200\nSTATUS_INTERVAL=30\nSESSIONS_INTERVAL=5\nTOFU_INTERVAL=abc\nTOFU_DROP_DIR=/x\n",
        "NOTES_INTERVAL=7\nSTATUS_INTERVAL=9\nSESSIONS_INTERVAL=\nTOFU_INTERVAL=05\nTOFU_DROP_DIR=/x\n",
        "SESSIONS_INTERVAL=40\nTOFU_INTERVAL=300\nTOFU_DROP_DIR='/drop dir'\n",
    ];

    /// What the shell core reads from a manifest, with `env` as the only environment.
    const VIEW: &str = r#"
    NAME="" ROUTE="" BUILD="" INTERVAL="" TITLE="" SUMMARY="" CSP="" SLASH=redirect ROOT_FILES="" FINGERPRINT=""
    TIMEOUT=900 ENABLED=""
    . "$1" >/dev/null 2>&1
    ENABLED=${ENABLED:-yes}
    for k in NAME ROUTE BUILD INTERVAL TITLE SUMMARY CSP SLASH ROOT_FILES FINGERPRINT TIMEOUT ENABLED; do
        eval "printf '%s=%s\n' \"\$k\" \"\$$k\""
    done
    "#;

    fn features_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("features")
    }

    #[test]
    fn every_feature_toml_agrees_with_its_manifest() {
        let mut compared = 0;
        for scene in SCENES {
            let text = format!("ALLOWED_LOGINS=a@example.com\n{scene}");
            let checked = check_text(
                &text,
                Path::new("/c/lookingglass.conf"),
                Path::new("/c/.run"),
                Path::new("/home/portal"),
            );
            let config = checked
                .config
                .unwrap_or_else(|| panic!("{scene:?} passes: {:?}", checked.problems));
            let features = discover(&features_dir(), &config, true).expect("every feature.toml loads");
            assert!(features.len() >= 4, "notes, sessions, status and tofu at least");
            for feature in features {
                let manifest = features_dir().join(&feature.name).join("manifest");
                let output = Command::new("sh")
                    .env_clear()
                    .env("PATH", "/usr/bin:/bin")
                    .envs(config.iter())
                    .arg("-c")
                    .arg(VIEW)
                    .arg("sh")
                    .arg(&manifest)
                    .output()
                    .expect("sh runs");
                assert!(output.status.success(), "{} sources", manifest.display());
                let shell = String::from_utf8(output.stdout).expect("the manifest's values are UTF-8");
                let rust = feature.manifest_lines().join("\n") + "\n";
                assert_eq!(rust, shell, "{} under {scene:?}", feature.name);
                compared += 1;
            }
        }
        assert!(compared >= 16, "four scenes of four features at least");
    }

    #[test]
    fn a_directory_with_a_manifest_and_no_feature_toml_is_refused() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir(dir.path().join("lonely")).expect("a feature directory");
        std::fs::write(dir.path().join("lonely/manifest"), "NAME=lonely\n").expect("a manifest");
        std::fs::create_dir(dir.path().join("not-a-feature")).expect("a plain directory");
        let config = check_text(
            "ALLOWED_LOGINS=a@example.com\n",
            Path::new("/c"),
            Path::new("/c/.run"),
            Path::new("/h"),
        )
        .config
        .expect("passes");
        let error = discover(dir.path(), &config, true).expect_err("refused").to_string();
        assert!(error.contains("needs a feature.toml"), "{error}");
    }

    #[test]
    fn two_features_may_not_claim_one_path() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        for (name, extra) in [("aaa", "root_files = [\"bbb\"]\n"), ("bbb", "")] {
            std::fs::create_dir(dir.path().join(name)).expect("a feature directory");
            std::fs::write(
                dir.path().join(name).join("feature.toml"),
                format!("name = \"{name}\"\nroute = \"/{name}\"\nbuild = \"./b\"\ninterval = 5\n")
                    + "title = \"T\"\nsummary = \"S\"\n"
                    + extra,
            )
            .expect("a feature.toml");
        }
        let config = check_text(
            "ALLOWED_LOGINS=a@example.com\n",
            Path::new("/c"),
            Path::new("/c/.run"),
            Path::new("/h"),
        )
        .config
        .expect("passes");
        let error = discover(dir.path(), &config, false).expect_err("refused").to_string();
        assert_eq!(
            error, "feature 'bbb' claims /bbb, which another feature or the portal already serves",
            "the shell core's message"
        );
    }
}
