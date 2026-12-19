//! The rules for the build stamp: what `build.rs` hands the compiler, given the environment and git's answers.
//!
//! `build.rs` includes this file by path and does the reading and printing. The library compiles it only for its
//! tests, so the rules are tested without a build.
//!
//! - A value given in the environment wins, and a malformed one is an error: the build fails.
//! - The build number is canonical decimal that fits a `u64`. Without a count (no git, or a shallow clone) it is 0.
//! - A build from modified sources is `dirty`, and its build number is 0 whatever else is known: it must never
//!   look like a release.

use std::fmt;

/// The variable that gives the build number, and the name the compiler gets it under.
pub(crate) const NUMBER: &str = "LG_BUILD_NUMBER";
/// The variable that gives the commit.
pub(crate) const COMMIT: &str = "LG_BUILD_COMMIT";
/// The variable that gives the commit's date.
pub(crate) const DATE: &str = "LG_BUILD_DATE";
/// The values given in the environment. An unset or empty variable is `None`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Given<'a> {
    /// [`NUMBER`].
    pub(crate) number: Option<&'a str>,
    /// [`COMMIT`].
    pub(crate) commit: Option<&'a str>,
    /// [`DATE`].
    pub(crate) date: Option<&'a str>,
}

/// What git said. Everything is `None` or `false` outside a checkout.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Git<'a> {
    /// `git rev-list --count HEAD`, or `None` in a shallow clone, which cannot count.
    pub(crate) count: Option<&'a str>,
    /// `git rev-parse HEAD`.
    pub(crate) commit: Option<&'a str>,
    /// The commit's date, `%cs`.
    pub(crate) date: Option<&'a str>,
    /// Whether anything the binary is built from differs from the commit.
    pub(crate) dirty: bool,
}

/// The stamp the compiler gets.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// The build number, 0 for "not a release".
    pub(crate) number: u64,
    /// The commit, or empty when unknown.
    pub(crate) commit: String,
    /// The commit's date as `YYYY-MM-DD`, or empty when unknown.
    pub(crate) date: String,
    /// Whether the sources were modified.
    pub(crate) dirty: bool,
}

/// A value from the environment that is not what its variable needs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BadOverride {
    /// The variable's name.
    pub(crate) var: &'static str,
    /// What it should hold.
    pub(crate) want: &'static str,
}

impl fmt::Display for BadOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} must be {}", self.var, self.want)
    }
}

/// Works out the stamp.
///
/// # Errors
///
/// Returns [`BadOverride`] for a value in `given` that is malformed. A malformed answer from git is not an error:
/// that value is unknown.
pub(crate) fn stamp(given: Given<'_>, git: Git<'_>) -> Result<Stamp, BadOverride> {
    let number = match given.number {
        Some(value) => number(value).ok_or(BadOverride {
            var: NUMBER,
            want: "a whole number that fits 64 bits, in digits only",
        })?,
        None => git.count.and_then(number).unwrap_or(0),
    };
    let commit = match given.commit {
        Some(value) if is_commit(value) => value,
        Some(_) => {
            return Err(BadOverride {
                var: COMMIT,
                want: "7 to 40 lower-case hex digits",
            });
        }
        None => git.commit.filter(|v| is_commit(v)).unwrap_or_default(),
    };
    let date = match given.date {
        Some(value) if is_date(value) => value,
        Some(_) => {
            return Err(BadOverride {
                var: DATE,
                want: "a date as YYYY-MM-DD",
            });
        }
        None => git.date.filter(|v| is_date(v)).unwrap_or_default(),
    };
    Ok(Stamp {
        number: if git.dirty { 0 } else { number },
        commit: commit.to_owned(),
        date: date.to_owned(),
        dirty: git.dirty,
    })
}

/// A build number: digits only (no sign, no space) that fit a `u64`.
fn number(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Whether `value` is a commit hash, short or full.
fn is_commit(value: &str) -> bool {
    (7..=40).contains(&value.len()) && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `value` is `YYYY-MM-DD` with a month from 01 to 12 and a day from 01 to 31. The day is not checked
/// against the month.
fn is_date(value: &str) -> bool {
    let mut parts = value.split('-');
    let (Some(year), Some(month), Some(day), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let digits = |part: &str, len: usize| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    digits(year, 4)
        && digits(month, 2)
        && digits(day, 2)
        && month.parse().is_ok_and(|m: u8| (1..=12).contains(&m))
        && day.parse().is_ok_and(|d: u8| (1..=31).contains(&d))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "abc1234def5678900000000000000000000000ff";
    const GIT: Git<'_> = Git {
        count: Some("17"),
        commit: Some(HASH),
        date: Some("2026-12-18"),
        dirty: false,
    };
    const NOTHING: Given<'_> = Given {
        number: None,
        commit: None,
        date: None,
    };

    #[test]
    fn git_alone_gives_the_count_the_commit_and_the_date() {
        assert_eq!(
            stamp(NOTHING, GIT),
            Ok(Stamp {
                number: 17,
                commit: HASH.to_owned(),
                date: "2026-12-18".to_owned(),
                dirty: false,
            }),
            "a clean full checkout"
        );
    }

    #[test]
    fn nothing_known_is_build_0_and_unknown() {
        assert_eq!(
            stamp(NOTHING, Git::default()),
            Ok(Stamp {
                number: 0,
                commit: String::new(),
                date: String::new(),
                dirty: false,
            }),
            "no git and no variables"
        );
    }

    #[test]
    fn a_shallow_clone_is_build_0_with_its_commit() {
        let got = stamp(NOTHING, Git { count: None, ..GIT }).expect("no override, no error");
        assert_eq!(got.number, 0, "no count, so not a release");
        assert_eq!(got.commit, HASH, "the commit is still known");
    }

    #[test]
    fn a_dirty_tree_is_build_0_even_with_a_number_given() {
        let dirty = Git { dirty: true, ..GIT };
        let got = stamp(NOTHING, dirty).expect("no override, no error");
        assert_eq!((got.number, got.dirty), (0, true), "git's count is dropped");
        assert_eq!(got.commit, HASH, "the commit it was modified from is kept");
        let given = Given {
            number: Some("42"),
            ..NOTHING
        };
        let got = stamp(given, dirty).expect("42 is well formed");
        assert_eq!((got.number, got.dirty), (0, true), "a given number is dropped too");
    }

    #[test]
    fn a_given_value_wins_over_git() {
        let given = Given {
            number: Some("0042"),
            commit: Some("abcdef1"),
            date: Some("2025-01-31"),
        };
        assert_eq!(
            stamp(given, GIT),
            Ok(Stamp {
                number: 42,
                commit: "abcdef1".to_owned(),
                date: "2025-01-31".to_owned(),
                dirty: false,
            }),
            "all three given; the number is made canonical"
        );
        assert_eq!(
            stamp(given, Git::default()).map(|s| s.number),
            Ok(42),
            "and without git"
        );
    }

    #[test]
    fn a_malformed_number_is_an_error() {
        for bad in ["x1", "1x", "+5", "-5", " 5", "5 ", "1.0", "99999999999999999999999"] {
            let given = Given {
                number: Some(bad),
                ..NOTHING
            };
            let error = stamp(given, GIT).expect_err("a malformed number is refused");
            assert_eq!(error.var, NUMBER, "{bad:?} is blamed on the number");
        }
        let largest = Given {
            number: Some("18446744073709551615"),
            ..NOTHING
        };
        assert_eq!(
            stamp(largest, GIT).map(|s| s.number),
            Ok(u64::MAX),
            "the largest that fits"
        );
    }

    #[test]
    fn a_malformed_commit_is_an_error() {
        for bad in ["abc123", "ABCDEF1", "abcdefg", "abc1234 ", &"a".repeat(41)] {
            let given = Given {
                commit: Some(bad),
                ..NOTHING
            };
            let error = stamp(given, GIT).expect_err("a malformed commit is refused");
            assert_eq!(error.var, COMMIT, "{bad:?} is blamed on the commit");
        }
    }

    #[test]
    fn a_malformed_or_impossible_date_is_an_error() {
        for bad in [
            "9999-99-99",
            "2026-00-10",
            "2026-13-10",
            "2026-12-00",
            "2026-12-32",
            "2026-1-01",
            "26-12-18",
            "2026/12/18",
            "2026-12-18 ",
            "2026-12-18-01",
            "2026-+1-01",
        ] {
            let given = Given {
                date: Some(bad),
                ..NOTHING
            };
            let error = stamp(given, GIT).expect_err("a malformed date is refused");
            assert_eq!(error.var, DATE, "{bad:?} is blamed on the date");
        }
        for good in ["2026-01-01", "2026-12-31", "0001-02-29"] {
            let given = Given {
                date: Some(good),
                ..NOTHING
            };
            assert_eq!(
                stamp(given, GIT).map(|s| s.date),
                Ok(good.to_owned()),
                "{good} is a date"
            );
        }
    }

    #[test]
    fn a_malformed_answer_from_git_is_unknown_not_an_error() {
        let odd = Git {
            count: Some("many"),
            commit: Some("HEAD"),
            date: Some("yesterday"),
            dirty: false,
        };
        assert_eq!(
            stamp(NOTHING, odd),
            Ok(Stamp {
                number: 0,
                commit: String::new(),
                date: String::new(),
                dirty: false,
            }),
            "git's oddities are dropped"
        );
    }

    #[test]
    fn the_error_names_the_variable() {
        let given = Given {
            number: Some("x"),
            ..NOTHING
        };
        let error = stamp(given, GIT).expect_err("x is not a number");
        assert!(
            error.to_string().starts_with("LG_BUILD_NUMBER must be "),
            "the message starts with the variable: {error}"
        );
    }
}
