//! `lookingglass version`, through the built binary: what a person or a script sees.
//!
//! The tests run the binary with its output in a pipe, so "on a terminal" is covered by the unit tests in
//! `src/cli.rs` and not here. This file sits beside the shell tests; cargo only reads the `.rs` files.

// Integration tests are always built with `cfg(test)`. Saying so keeps `clippy::tests_outside_test_module` satisfied.
#[cfg(test)]
mod behaviour {
    use std::path::Path;
    use std::process::{Command, Output, Stdio};

    const ESC: char = '\u{1b}';

    /// Runs the binary with `args` and, when given, `NO_COLOR`; any `NO_COLOR` of the test's own is dropped.
    fn lg(args: &[&str], no_color: Option<&str>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lookingglass"));
        command.args(args).env_remove("NO_COLOR");
        if let Some(value) = no_color {
            command.env("NO_COLOR", value);
        }
        command.output().expect("the binary runs")
    }

    fn stdout(output: &Output) -> String {
        String::from_utf8(output.stdout.clone()).expect("standard output is UTF-8")
    }

    #[test]
    fn version_prints_one_plain_line() {
        let output = lg(&["version"], None);
        assert_eq!(output.status.code(), Some(0), "version exits 0");
        let out = stdout(&output);
        let prefix = format!("lookingglass {} build ", env!("CARGO_PKG_VERSION"));
        assert!(out.starts_with(&prefix), "{out:?} starts with {prefix:?}");
        assert!(out.ends_with(")\n"), "{out:?} ends with the bracketed commit");
        assert_eq!(out.lines().count(), 1, "one line");
        assert!(!out.contains(ESC), "no escape sequence into a pipe");
        assert!(output.stderr.is_empty(), "nothing on standard error");
    }

    #[test]
    fn the_build_number_is_digits() {
        let out = stdout(&lg(&["version"], None));
        let number = out
            .split(' ')
            .nth(3)
            .expect("the line has a fourth word, after `build`");
        assert!(
            !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()),
            "{number:?} is a build number"
        );
    }

    #[test]
    fn color_always_colours_a_pipe_and_color_never_does_not() {
        assert!(
            stdout(&lg(&["--color", "always", "version"], None)).contains(ESC),
            "--color always writes escape sequences"
        );
        assert!(
            stdout(&lg(&["--color", "always", "version"], Some("1"))).contains(ESC),
            "--color always beats NO_COLOR"
        );
        for no_color in [None, Some("1")] {
            assert!(
                !stdout(&lg(&["--color", "never", "version"], no_color)).contains(ESC),
                "--color never is plain with NO_COLOR={no_color:?}"
            );
            assert!(
                !stdout(&lg(&["version"], no_color)).contains(ESC),
                "a pipe is plain with NO_COLOR={no_color:?}"
            );
        }
    }

    #[test]
    fn json_is_one_document_with_a_schema() {
        let output = lg(&["version", "--json"], None);
        assert_eq!(output.status.code(), Some(0), "version --json exits 0");
        let out = stdout(&output);
        assert_eq!(out.lines().count(), 1, "one line");
        let value: serde_json::Value = serde_json::from_str(&out).expect("the output is JSON");
        let object = value.as_object().expect("the document is an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["build", "commit", "commit_date", "dirty", "name", "schema", "version"],
            "exactly these fields"
        );
        assert_eq!(value["schema"], 1, "schema 1");
        assert_eq!(value["name"], "lookingglass", "the command's name");
        assert_eq!(value["version"], env!("CARGO_PKG_VERSION"), "the package version");
        assert!(value["build"].is_u64(), "build is a number");
        assert!(value["dirty"].is_boolean(), "dirty is true or false");
        assert!(
            value["commit"].is_null() || value["commit"].is_string(),
            "commit is a string or null"
        );
    }

    #[test]
    fn json_and_text_agree() {
        let value: serde_json::Value =
            serde_json::from_str(&stdout(&lg(&["--json", "version"], None))).expect("the output is JSON");
        let line = stdout(&lg(&["version"], None));
        let build = format!(" build {} ", value["build"]);
        assert!(line.contains(&build), "{line:?} carries the build number {build:?}");
        if let Some(commit) = value["commit"].as_str() {
            let short: String = commit.chars().take(7).collect();
            assert!(line.contains(&short), "{line:?} carries the short commit {short}");
        }
    }

    /// The first line of `git <args>` in the package directory, or none if git is missing or fails.
    fn git(args: &[&str]) -> Option<String> {
        let output = Command::new("git")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8(output.stdout).ok()?;
        stdout.lines().next().map(|line| line.trim().to_owned())
    }

    /// The binary against the checkout it was built in: the commit is `HEAD`, and the build number is the count of
    /// commits, or 0 where the build has none to give (a shallow clone, modified sources). `build.rs` asks cargo to
    /// rebuild when `HEAD` moves, so a binary that reports an older commit fails here.
    ///
    /// This passes without checking anything outside a git checkout, and with a build variable set, since the
    /// binary then reports what it was told. scripts/stamp-test.sh covers those cases and the modified one.
    #[test]
    fn the_stamp_is_the_checkout_it_was_built_in() {
        let given = ["LG_BUILD_NUMBER", "LG_BUILD_COMMIT", "LG_BUILD_DATE"]
            .iter()
            .any(|var| std::env::var_os(var).is_some_and(|value| !value.is_empty()));
        let own_checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join(".git").exists()
            && git(&["rev-parse", "--show-prefix"]).is_some_and(|prefix| prefix.is_empty());
        if given || !own_checkout {
            return;
        }
        let value: serde_json::Value =
            serde_json::from_str(&stdout(&lg(&["version", "--json"], None))).expect("the output is JSON");
        let head = git(&["rev-parse", "HEAD"]).expect("git names HEAD");
        assert_eq!(value["commit"], head.as_str(), "the binary was built from HEAD");
        let date = git(&["log", "-1", "--format=%cs"]).expect("git dates HEAD");
        assert_eq!(value["commit_date"], date.as_str(), "the date is HEAD's");
        let shallow = git(&["rev-parse", "--is-shallow-repository"]).as_deref() != Some("false");
        let want: u64 = if shallow || value["dirty"] == true {
            0
        } else {
            git(&["rev-list", "--count", "HEAD"])
                .expect("git counts the commits")
                .parse()
                .expect("the count is a number")
        };
        assert_eq!(
            value["build"], want,
            "the build number is the commit count, or 0 (shallow: {shallow}, dirty: {})",
            value["dirty"]
        );
    }

    #[test]
    fn a_closed_pipe_is_quiet_and_exits_141() {
        for args in [&["version"][..], &["version", "--json"][..], &["--help"][..]] {
            let (reader, writer) = std::io::pipe().expect("a pipe");
            drop(reader);
            let output = Command::new(env!("CARGO_BIN_EXE_lookingglass"))
                .args(args)
                .stdout(Stdio::from(writer))
                .stderr(Stdio::piped())
                .output()
                .expect("the binary runs");
            assert_eq!(
                output.status.code(),
                Some(141),
                "{args:?} exits as SIGPIPE would have it"
            );
            assert!(output.stderr.is_empty(), "{args:?} says nothing about it");
        }
    }

    #[test]
    fn color_never_keeps_help_and_errors_plain() {
        for args in [
            &["--color", "never", "--help"][..],
            &["--color=never", "help", "version"][..],
            &["--color", "never", "bogus"][..],
        ] {
            let output = lg(args, None);
            assert!(!stdout(&output).contains(ESC), "{args:?}: plain standard output");
            assert!(!output.stderr.contains(&0x1b), "{args:?}: plain standard error");
        }
        assert!(
            stdout(&lg(&["--color", "always", "--help"], None)).contains(ESC),
            "--color always colours the help into a pipe"
        );
    }

    #[test]
    fn usage_errors_exit_64() {
        for args in [&["no-such-command"][..], &["version", "extra"][..], &["--json"][..]] {
            let output = lg(args, None);
            assert_eq!(output.status.code(), Some(64), "{args:?} exits 64");
            assert!(output.stdout.is_empty(), "{args:?} writes nothing to standard output");
            assert!(!output.stderr.is_empty(), "{args:?} explains itself on standard error");
        }
    }

    #[test]
    fn help_and_no_command_exit_0() {
        for args in [&[][..], &["help"][..], &["--help"][..]] {
            let output = lg(args, None);
            assert_eq!(output.status.code(), Some(0), "{args:?} exits 0");
            assert!(stdout(&output).contains("Usage:"), "{args:?} prints the help");
        }
    }
}
