//! Which directories are features, and which sets of them are refused.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod discovery {
    use std::path::Path;

    use lookingglass::config::check_text;
    use lookingglass::feature::discover;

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
            "it names both"
        );
    }
}
