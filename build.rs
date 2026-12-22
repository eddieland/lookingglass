//! Records what the binary is built from: a build number, the commit, the commit's date and whether the sources
//! were modified.
//!
//! The build number is the count of commits behind `HEAD`, which on `main` is the number a release is tagged with
//! (design/rust.md, "Versions are build numbers"). Three values can be given in the environment instead, for a
//! build from a source tree with no `.git`. A malformed one fails the build.
//!
//! | Variable          | Value                                 | Without git and without the variable |
//! | ----------------- | ------------------------------------- | ------------------------------------ |
//! | `LG_BUILD_NUMBER` | a whole number that fits 64 bits      | `0`, which means "not a release"     |
//! | `LG_BUILD_COMMIT` | 7 to 40 lower-case hex digits         | empty: unknown                       |
//! | `LG_BUILD_DATE`   | `YYYY-MM-DD`, month 01-12, day 01-31  | empty: unknown                       |
//!
//! A checkout whose [`INPUTS`] differ from the commit is dirty: the build number is then 0 whatever the count or
//! the variable says, and `version` marks the commit `-dirty`.
//!
//! The rules are in `src/stamp.rs`, which the library's tests cover; this file reads the environment, asks git and
//! prints. scripts/stamp-test.sh builds real checkouts to check the two together. This script uses only `std` and
//! the `git` on `PATH`, so the package has no build dependency.

use std::env;
use std::path::Path;
use std::process::{Command, ExitCode};

use stamp::{BadOverride, Git, Given};

#[path = "src/stamp.rs"]
mod stamp;

/// What the binary is built from, as paths in the package directory. A change to one of them makes the checkout
/// dirty, and cargo runs this script again, so the stamp is never older than the code it is compiled into.
const INPUTS: [&str; 9] = [
    "Cargo.toml",
    "Cargo.lock",
    "build.rs",
    "src",
    "rust-toolchain.toml",
    ".cargo",
    // Compiled in by src/control.rs.
    "service/dev.eddie.lookingglass.plist.in",
    "service/dev.eddie.lookingglass.daemon.plist.in",
    "service/lookingglass.service.in",
];

/// The name the compiler gets `true` or `false` under: whether the sources were modified. It cannot be given.
const DIRTY: &str = "LG_BUILD_DIRTY";

/// The warning when the package directory has a `.git` and git gives no answer about it.
const UNREADABLE: &str = concat!(
    "there is a .git here, but `git` could not read it (is git installed, and does this account own the checkout? ",
    "`git status` will say), so this builds as `build 0 (unknown commit)`",
);

fn main() -> ExitCode {
    for path in INPUTS {
        if Path::new(path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let checkout = in_own_checkout();
    if checkout {
        watch_head();
    } else if Path::new(".git").exists() {
        println!("cargo:warning={UNREADABLE}");
    }
    match emit(checkout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("build.rs: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Hands the stamp to rustc as environment variables.
fn emit(checkout: bool) -> Result<(), BadOverride> {
    let number = given(stamp::NUMBER);
    let commit = given(stamp::COMMIT);
    let date = given(stamp::DATE);
    let git_count = checkout.then(commit_count).flatten();
    let git_commit = checkout.then(|| git_line(&["rev-parse", "HEAD"])).flatten();
    let git_date = checkout.then(|| git_line(&["log", "-1", "--format=%cs"])).flatten();
    let dirty = checkout && is_dirty();
    let stamp = stamp::stamp(
        Given {
            number: number.as_deref(),
            commit: commit.as_deref(),
            date: date.as_deref(),
        },
        Git {
            count: git_count.as_deref(),
            commit: git_commit.as_deref(),
            date: git_date.as_deref(),
            dirty,
        },
    )?;
    if dirty && number.is_some() {
        println!(
            "cargo:warning={} is ignored: the sources differ from the commit, so this is build 0",
            stamp::NUMBER
        );
    }
    println!("cargo:rustc-env={}={}", stamp::NUMBER, stamp.number);
    println!("cargo:rustc-env={}={}", stamp::COMMIT, stamp.commit);
    println!("cargo:rustc-env={}={}", stamp::DATE, stamp.date);
    println!("cargo:rustc-env={}={}", DIRTY, stamp.dirty);
    // The target triple this is built for, which names the release tarball the updater looks for. Cargo always
    // sets it for a build script; were it missing, the updater would find no tarball for this machine.
    println!(
        "cargo:rustc-env=LG_BUILD_TARGET={}",
        env::var("TARGET").unwrap_or_default()
    );
    Ok(())
}

/// The value of an environment variable, where unset and empty are the same. Cargo runs this script again when
/// the variable changes.
fn given(var: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed={var}");
    env::var(var).ok().filter(|value| !value.is_empty())
}

/// The first line of `git <args>` run in the package directory, or none if git is missing or fails.
fn git_line(args: &[&str]) -> Option<String> {
    let stdout = git_output(args)?;
    stdout.lines().next().map(|line| line.trim().to_owned())
}

/// Everything `git <args>` printed, or none if git is missing or fails.
fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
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

/// Whether any of [`INPUTS`] differs from the commit: modified, staged, deleted or new and not ignored. If git
/// cannot say, the checkout counts as dirty, which costs only the build number.
fn is_dirty() -> bool {
    // `--no-optional-locks`: a build must not take the index lock from a git command the person is running.
    let mut args = vec!["--no-optional-locks", "status", "--porcelain", "--"];
    args.extend(INPUTS);
    git_output(&args).is_none_or(|changes| !changes.is_empty())
}

/// Asks cargo to run this script again when `HEAD` moves: a new commit, a reset or another branch.
///
/// `logs/HEAD` gains a line on every such move, wherever the branch itself is stored. The branch's own file is not
/// enough: after `git pack-refs` (which `git gc` runs) it does not exist until the next commit creates it, and cargo
/// cannot watch for that without running this script on every build.
fn watch_head() {
    let mut watched_log = false;
    for name in ["HEAD", "logs/HEAD", "packed-refs"] {
        // `--git-path` answers for a linked worktree too, where `.git` is a file.
        if let Some(path) = git_line(&["rev-parse", "--git-path", name])
            && Path::new(&path).exists()
        {
            println!("cargo:rerun-if-changed={path}");
            watched_log |= name == "logs/HEAD";
        }
    }
    // With no reflog (`core.logAllRefUpdates` off), watch the branch's file whether or not it exists. Cargo treats
    // a missing path as changed, so with packed refs this script then runs on every build: slower, and never stale.
    if !watched_log
        && let Some(branch) = git_line(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git_line(&["rev-parse", "--git-path", &branch])
    {
        println!("cargo:rerun-if-changed={path}");
    }
}
