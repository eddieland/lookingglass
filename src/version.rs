//! What `lookingglass version` reports: the package version, the build number and the commit.
//!
//! `build.rs` records the last three at build time, and whether the sources differed from the commit. "Newer"
//! means a greater build number (design/rust.md, "Versions are build numbers"); the package version is for people.

use clap::builder::styling::Style;
use serde::Serialize;

use crate::color::paint;

/// The `schema` of the document `version --json` prints. Raise it when a field changes meaning.
pub const SCHEMA: u32 = 1;

/// How many characters of the commit the plain line shows.
const SHORT_COMMIT: usize = 7;

/// What a binary was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildInfo {
    /// The command's name.
    pub name: &'static str,
    /// The package version in `Cargo.toml`.
    pub version: &'static str,
    /// The count of commits behind the commit this was built from. 0 when the build could not count them (no git,
    /// or a shallow clone) and when it is [`dirty`](Self::dirty): such a build is never a release.
    pub build: u64,
    /// The full hash of the commit, if the build knew it.
    pub commit: Option<&'static str>,
    /// The commit's date as `YYYY-MM-DD`, if the build knew it.
    pub commit_date: Option<&'static str>,
    /// Whether the sources the binary was built from differed from the commit.
    pub dirty: bool,
}

/// What `build.rs` recorded. A build number that is not a `u64` in digits stops the compiler here, so nothing at
/// run time has to handle one.
const BUILD: u64 = decimal(env!("LG_BUILD_NUMBER"));

/// The document `version --json` prints.
#[derive(Debug, Serialize)]
struct Document<'a> {
    /// Always [`SCHEMA`].
    schema: u32,
    /// [`BuildInfo::name`].
    name: &'a str,
    /// [`BuildInfo::version`].
    version: &'a str,
    /// [`BuildInfo::build`].
    build: u64,
    /// [`BuildInfo::commit`], `null` when unknown.
    commit: Option<&'a str>,
    /// [`BuildInfo::commit_date`], `null` when unknown.
    commit_date: Option<&'a str>,
    /// [`BuildInfo::dirty`].
    dirty: bool,
}

impl BuildInfo {
    /// What this binary was built from.
    pub const fn current() -> Self {
        Self {
            name: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
            build: BUILD,
            commit: known(env!("LG_BUILD_COMMIT")),
            commit_date: known(env!("LG_BUILD_DATE")),
            dirty: matches!(env!("LG_BUILD_DIRTY").as_bytes(), b"true"),
        }
    }

    /// The one line `version` prints, without a newline: `lookingglass 0.1.0 build 15 (abc1234 2026-12-18)`.
    ///
    /// The part in brackets is the short commit and its date, whichever are known, or `unknown commit`. A build
    /// from modified sources reads `build 0 (abc1234-dirty 2026-12-18)`. With `color`, the name and numbers are
    /// bold and the bracketed detail is dim.
    pub fn line(&self, color: bool) -> String {
        let mark = if self.dirty { "-dirty" } else { "" };
        let short: Option<String> = self
            .commit
            .map(|c| c.chars().take(SHORT_COMMIT).chain(mark.chars()).collect());
        let detail = match (short.as_deref(), self.commit_date) {
            (Some(commit), Some(date)) => format!("({commit} {date})"),
            (Some(only), None) | (None, Some(only)) => format!("({only})"),
            (None, None) => "(unknown commit)".to_owned(),
        };
        let head = format!("{} {} build {}", self.name, self.version, self.build);
        format!(
            "{} {}",
            paint(&head, Style::new().bold(), color),
            paint(&detail, Style::new().dimmed(), color)
        )
    }

    /// The document `version --json` prints, on one line without a newline.
    ///
    /// # Errors
    ///
    /// Returns the serialiser's error. The document holds only strings and numbers, so none is expected.
    pub fn json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&Document {
            schema: SCHEMA,
            name: self.name,
            version: self.version,
            build: self.build,
            commit: self.commit,
            commit_date: self.commit_date,
            dirty: self.dirty,
        })
    }
}

/// A value from `build.rs`, where empty means unknown.
const fn known(value: &'static str) -> Option<&'static str> {
    if value.is_empty() { None } else { Some(value) }
}

/// The number that `digits` spells in decimal.
///
/// # Panics
///
/// Panics unless `digits` is one or more ASCII digits that fit a `u64`. It is called only while compiling, on
/// what `build.rs` wrote, so the panic is a compile error.
const fn decimal(digits: &str) -> u64 {
    let bytes = digits.as_bytes();
    assert!(!bytes.is_empty(), "build.rs wrote an empty build number");
    let mut number: u64 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        assert!(
            byte.is_ascii_digit(),
            "build.rs wrote a build number that is not digits"
        );
        let digit = (byte - b'0') as u64;
        number = match number.checked_mul(10) {
            Some(tens) => match tens.checked_add(digit) {
                Some(sum) => sum,
                None => panic!("build.rs wrote a build number too large for 64 bits"),
            },
            None => panic!("build.rs wrote a build number too large for 64 bits"),
        };
        i += 1;
    }
    number
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: BuildInfo = BuildInfo {
        name: "lookingglass",
        version: "0.1.0",
        build: 15,
        commit: Some("abc1234def5678900000000000000000000000ff"),
        commit_date: Some("2026-12-18"),
        dirty: false,
    };

    const DIRTY: BuildInfo = BuildInfo {
        build: 0,
        dirty: true,
        ..RELEASE
    };

    const NO_GIT: BuildInfo = BuildInfo {
        build: 0,
        commit: None,
        commit_date: None,
        ..RELEASE
    };

    #[test]
    fn plain_line_has_version_build_short_commit_and_date() {
        assert_eq!(
            RELEASE.line(false),
            "lookingglass 0.1.0 build 15 (abc1234 2026-12-18)",
            "the plain line"
        );
    }

    #[test]
    fn plain_line_without_git_says_so() {
        assert_eq!(
            NO_GIT.line(false),
            "lookingglass 0.1.0 build 0 (unknown commit)",
            "a build outside git"
        );
    }

    #[test]
    fn plain_line_with_half_the_detail_shows_that_half() {
        let no_date = BuildInfo {
            commit_date: None,
            ..RELEASE
        };
        assert_eq!(
            no_date.line(false),
            "lookingglass 0.1.0 build 15 (abc1234)",
            "a commit and no date"
        );
        let no_commit = BuildInfo {
            commit: None,
            ..RELEASE
        };
        assert_eq!(
            no_commit.line(false),
            "lookingglass 0.1.0 build 15 (2026-12-18)",
            "a date and no commit"
        );
    }

    #[test]
    fn a_dirty_build_is_marked_in_the_line_and_the_document() {
        assert_eq!(
            DIRTY.line(false),
            "lookingglass 0.1.0 build 0 (abc1234-dirty 2026-12-18)",
            "the mark follows the short commit"
        );
        let json = DIRTY.json().expect("the document serialises");
        let value: serde_json::Value = serde_json::from_str(&json).expect("the document parses");
        assert_eq!(value["dirty"], true, "dirty is true");
        assert_eq!(value["build"], 0, "a dirty build has no build number");
        assert_eq!(
            value["commit"], "abc1234def5678900000000000000000000000ff",
            "the commit itself carries no mark"
        );
    }

    #[test]
    fn decimal_reads_digits() {
        assert_eq!(decimal("0"), 0, "zero");
        assert_eq!(decimal("0042"), 42, "leading zeros");
        assert_eq!(decimal("18446744073709551615"), u64::MAX, "the largest");
    }

    #[test]
    fn a_short_commit_is_shown_whole() {
        let short = BuildInfo {
            commit: Some("abc12"),
            ..RELEASE
        };
        assert_eq!(
            short.line(false),
            "lookingglass 0.1.0 build 15 (abc12 2026-12-18)",
            "a commit under seven characters"
        );
    }

    #[test]
    fn coloured_line_is_the_plain_line_plus_escapes() {
        let coloured = RELEASE.line(true);
        assert_eq!(
            coloured, "\u{1b}[1mlookingglass 0.1.0 build 15\u{1b}[0m \u{1b}[2m(abc1234 2026-12-18)\u{1b}[0m",
            "bold head, dim detail"
        );
        assert!(!RELEASE.line(false).contains('\u{1b}'), "the plain line has no escape");
    }

    #[test]
    fn json_has_the_schema_and_every_field() {
        let json = RELEASE.json().expect("the document serialises");
        let want = concat!(
            r#"{"schema":1,"name":"lookingglass","version":"0.1.0","build":15,"#,
            r#""commit":"abc1234def5678900000000000000000000000ff","commit_date":"2026-12-18","dirty":false}"#,
        );
        assert_eq!(json, want, "the document, field for field");
    }

    #[test]
    fn json_without_git_has_nulls_and_build_zero() {
        let json = NO_GIT.json().expect("the document serialises");
        let value: serde_json::Value = serde_json::from_str(&json).expect("the document parses");
        assert_eq!(value["build"], 0, "build is 0 outside git");
        assert!(value["commit"].is_null(), "commit is null outside git");
        assert!(value["commit_date"].is_null(), "commit_date is null outside git");
        assert_eq!(value["dirty"], false, "nothing to be dirty against");
    }

    #[test]
    fn this_build_reports_the_package_version() {
        let info = BuildInfo::current();
        assert_eq!(info.name, "lookingglass", "the command's name");
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"), "the package version");
        if info.dirty {
            assert_eq!(info.build, 0, "a dirty build has no build number");
        }
        if let Some(commit) = info.commit {
            assert!(
                commit.len() >= 7 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "{commit:?} is a commit hash"
            );
        }
    }
}
