//! What `lookingglass version` reports: the package version, the build number and the commit.
//!
//! `build.rs` records the last three at build time. "Newer" means a greater build number (design/rust.md,
//! "Versions are build numbers"); the package version is for people.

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
    /// or a shallow clone): such a build is never a release.
    pub build: u64,
    /// The full hash of the commit, if the build knew it.
    pub commit: Option<&'static str>,
    /// The commit's date as `YYYY-MM-DD`, if the build knew it.
    pub commit_date: Option<&'static str>,
}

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
}

impl BuildInfo {
    /// What this binary was built from.
    pub fn current() -> Self {
        Self {
            name: env!("CARGO_PKG_NAME"),
            version: env!("CARGO_PKG_VERSION"),
            // build.rs writes digits only; a number too large to hold reads as "not a release".
            build: env!("LG_BUILD_NUMBER").parse().unwrap_or(0),
            commit: known(env!("LG_BUILD_COMMIT")),
            commit_date: known(env!("LG_BUILD_DATE")),
        }
    }

    /// The one line `version` prints, without a newline: `lookingglass 0.1.0 build 15 (abc1234 2026-12-18)`.
    ///
    /// The part in brackets is the short commit and its date, whichever are known, or `unknown commit`. With
    /// `color`, the name and numbers are bold and the bracketed detail is dim.
    pub fn line(&self, color: bool) -> String {
        let short: Option<String> = self.commit.map(|c| c.chars().take(SHORT_COMMIT).collect());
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
        })
    }
}

/// A value from `build.rs`, where empty means unknown.
const fn known(value: &'static str) -> Option<&'static str> {
    if value.is_empty() { None } else { Some(value) }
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
            r#""commit":"abc1234def5678900000000000000000000000ff","commit_date":"2026-12-18"}"#,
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
    }

    #[test]
    fn this_build_reports_the_package_version() {
        let info = BuildInfo::current();
        assert_eq!(info.name, "lookingglass", "the command's name");
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"), "the package version");
        if let Some(commit) = info.commit {
            assert!(
                commit.len() >= 7 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "{commit:?} is a commit hash"
            );
        }
    }
}
