//! When output is coloured.
//!
//! Plain output is the contract (design/rust.md, "The CLI"): without a terminal, with `NO_COLOR` set, or with
//! `--color never`, not one escape sequence is written. Nothing else in the environment can turn colour on.

use std::ffi::OsStr;

use clap::ValueEnum;
use clap::builder::styling::Style;

/// The value of `--color`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum ColorWhen {
    /// Colour when the stream is a terminal and `NO_COLOR` is not set.
    #[default]
    Auto,
    /// Colour always, even into a pipe and even with `NO_COLOR` set.
    Always,
    /// Never colour.
    Never,
}

impl ColorWhen {
    /// Whether to colour a stream, given whether it is a terminal and whether `NO_COLOR` is set.
    pub const fn enabled(self, terminal: bool, no_color: bool) -> bool {
        match self {
            Self::Auto => terminal && !no_color,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

/// Whether a `NO_COLOR` value turns colour off: set and not empty, as <https://no-color.org> defines it.
pub fn no_color_set(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// `text` in `style` when `enabled`, and `text` unchanged otherwise.
pub fn paint(text: &str, style: Style, enabled: bool) -> String {
    if enabled {
        format!("{style}{text}{style:#}")
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn auto_needs_a_terminal_and_no_no_color() {
        for (terminal, no_color, want) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
            (false, true, false),
        ] {
            assert_eq!(
                ColorWhen::Auto.enabled(terminal, no_color),
                want,
                "auto with terminal={terminal} and NO_COLOR set={no_color}"
            );
        }
    }

    #[test]
    fn always_and_never_ignore_the_environment() {
        for terminal in [true, false] {
            for no_color in [true, false] {
                assert!(
                    ColorWhen::Always.enabled(terminal, no_color),
                    "always colours with terminal={terminal} and NO_COLOR set={no_color}"
                );
                assert!(
                    !ColorWhen::Never.enabled(terminal, no_color),
                    "never colours with terminal={terminal} and NO_COLOR set={no_color}"
                );
            }
        }
    }

    #[test]
    fn no_color_counts_only_when_not_empty() {
        assert!(!no_color_set(None), "an unset NO_COLOR leaves colour on");
        assert!(
            !no_color_set(Some(&OsString::new())),
            "an empty NO_COLOR leaves colour on"
        );
        for value in ["1", "0", "false"] {
            assert!(
                no_color_set(Some(&OsString::from(value))),
                "NO_COLOR={value} turns colour off"
            );
        }
    }

    #[test]
    fn paint_adds_escapes_only_when_enabled() {
        let dim = Style::new().dimmed();
        assert_eq!(paint("x", dim, false), "x", "plain text is unchanged");
        assert_eq!(
            paint("x", dim, true),
            "\u{1b}[2mx\u{1b}[0m",
            "styled text is wrapped and reset"
        );
    }
}
