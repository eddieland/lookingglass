//! Records what the binary is built from: a build number, the commit and the commit's date.
//!
//! The build number is the count of commits behind `HEAD`, which on `main` is the number a release is tagged with
//! (design/rust.md, "Versions are build numbers"). Each value can be given in the environment instead, for a build
//! from a source tree with no `.git`:
//!
//! | Variable          | Value                         | Without git and without the variable |
//! | ----------------- | ----------------------------- | ------------------------------------ |
//! | `LG_BUILD_NUMBER` | digits                        | `0`, which means "not a release"     |
//! | `LG_BUILD_COMMIT` | 7 to 40 lower-case hex digits | empty: unknown                       |
//! | `LG_BUILD_DATE`   | `YYYY-MM-DD`                  | empty: unknown                       |
//!
//! This script uses only `std` and the `git` on `PATH`, so the package has no build dependency.

use std::path::Path;
use std::process::{Command, ExitCode};
use std::{env, fmt};

/// A value from the environment that does not have the shape its variable needs.
#[derive(Debug)]
struct BadOverride {
    /// The variable's name.
    var: &'static str,
    /// What it should hold.
    want: &'static str,
}

impl fmt::Display for BadOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} must be {}", self.var, self.want)
    }
}

fn main() -> ExitCode {
    println!("cargo:rerun-if-changed=build.rs");
    let git = in_own_checkout();
    if git {
        watch_head();
    }
    match emit(git) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("build.rs: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Hands the three values to rustc as environment variables of the same names.
fn emit(git: bool) -> Result<(), BadOverride> {
    let number = value(
        "LG_BUILD_NUMBER",
        "digits",
        |v| v.bytes().all(|b| b.is_ascii_digit()),
        || git.then(commit_count).flatten(),
    )?;
    let commit = value(
        "LG_BUILD_COMMIT",
        "7 to 40 lower-case hex digits",
        |v| (7..=40).contains(&v.len()) && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        || git.then(|| git_line(&["rev-parse", "HEAD"])).flatten(),
    )?;
    let date = value("LG_BUILD_DATE", "a date as YYYY-MM-DD", is_date, || {
        git.then(|| git_line(&["log", "-1", "--format=%cs"])).flatten()
    })?;
    println!(
        "cargo:rustc-env=LG_BUILD_NUMBER={}",
        number.unwrap_or_else(|| "0".to_owned())
    );
    println!("cargo:rustc-env=LG_BUILD_COMMIT={}", commit.unwrap_or_default());
    println!("cargo:rustc-env=LG_BUILD_DATE={}", date.unwrap_or_default());
    Ok(())
}

/// One value: from the environment when the variable is set and well formed, else from git when git's answer is
/// well formed, else none.
fn value(
    var: &'static str,
    want: &'static str,
    valid: impl Fn(&str) -> bool,
    from_git: impl FnOnce() -> Option<String>,
) -> Result<Option<String>, BadOverride> {
    println!("cargo:rerun-if-env-changed={var}");
    match env::var(var) {
        Ok(given) if !given.is_empty() => {
            if valid(&given) {
                Ok(Some(given))
            } else {
                Err(BadOverride { var, want })
            }
        }
        _ => Ok(from_git().filter(|v| !v.is_empty() && valid(v))),
    }
}

/// Whether `s` looks like `YYYY-MM-DD`.
fn is_date(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// The first line of `git <args>` run in the package directory, or none if git is missing or fails.
fn git_line(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    stdout.lines().next().map(|line| line.trim().to_owned())
}

/// Whether the package directory is the top of a git checkout. A source tree unpacked inside some other repository
/// must not report that repository's commit.
fn in_own_checkout() -> bool {
    git_line(&["rev-parse", "--is-inside-work-tree"]).as_deref() == Some("true")
        && git_line(&["rev-parse", "--show-prefix"]).is_none_or(|prefix| prefix.is_empty())
}

/// The number of commits behind `HEAD`. A shallow clone cannot count them, so it gives none, never a wrong number.
fn commit_count() -> Option<String> {
    if git_line(&["rev-parse", "--is-shallow-repository"]).as_deref() != Some("false") {
        return None;
    }
    git_line(&["rev-list", "--count", "HEAD"])
}

/// Asks cargo to run this script again when `HEAD` moves: a new commit or another branch.
fn watch_head() {
    let mut names = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    names.extend(git_line(&["symbolic-ref", "-q", "HEAD"]));
    for name in names {
        // `--git-path` answers for a linked worktree too, where `.git` is a file.
        if let Some(path) = git_line(&["rev-parse", "--git-path", &name])
            && Path::new(&path).exists()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}
