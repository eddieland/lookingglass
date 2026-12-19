//! The command line: what `lookingglass <command>` parses, prints and exits with.
//!
//! The exit codes are the shell CLI's, which tests and habits rely on: 0, 1 for a failure, 64 for a usage error.

use std::ffi::OsString;
use std::io::{self, Write};

use clap::builder::styling::{AnsiColor, Color, Style, Styles};
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};

use crate::color::ColorWhen;
use crate::version::BuildInfo;

/// The exit code for success.
pub const EXIT_OK: u8 = 0;
/// The exit code when a command fails.
pub const EXIT_FAILURE: u8 = 1;
/// The exit code for a command line that cannot be understood, as in `sysexits.h` and the shell CLI.
pub const EXIT_USAGE: u8 = 64;

/// How clap's help and errors are styled when colour is on.
const STYLES: Styles = Styles::styled()
    .header(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green))).bold())
    .usage(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green))).bold())
    .literal(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Blue))).bold())
    .placeholder(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Cyan))))
    .error(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red))).bold())
    .valid(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green))))
    .invalid(Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow))));

/// A tailnet-only, read-only web front door for a small always-on box.
#[derive(Debug, Parser)]
#[command(name = "lookingglass", styles = STYLES)]
pub struct Cli {
    /// When to colour the output. `auto` colours only a terminal, and never when `NO_COLOR` is set.
    #[arg(long, global = true, value_enum, value_name = "WHEN", default_value_t = ColorWhen::Auto)]
    pub color: ColorWhen,

    /// Print one JSON document with a `schema` field instead of text.
    #[arg(long, global = true)]
    pub json: bool,

    /// What to do. With no command, the help is printed.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The commands. The rest of the shell CLI's arrive as they are ported (design/rust.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Print the version, the build number and the commit this was built from.
    Version,
}

/// What the process was started with, beyond its arguments. `main` reads it once, and tests make it up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Environment {
    /// Whether standard output is a terminal.
    pub stdout_terminal: bool,
    /// Whether standard error is a terminal.
    pub stderr_terminal: bool,
    /// Whether `NO_COLOR` is set and not empty.
    pub no_color: bool,
}

/// Runs the command line `args` (the program's name first), writing to `out` and `err`, and returns the exit code.
pub fn run<I, T>(args: I, environment: Environment, out: &mut dyn Write, err: &mut dyn Write) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => return report(&error, environment, out, err),
    };
    let color = cli.color.enabled(environment.stdout_terminal, environment.no_color);
    let written = match cli.command {
        Some(Command::Version) => version(&BuildInfo::current(), cli.json, color, out),
        None if cli.json => {
            let error = Cli::command().error(ErrorKind::MissingSubcommand, "--json needs a command that supports it");
            return report(&error, environment, out, err);
        }
        None => {
            let help = Cli::command().render_help();
            if color {
                write!(out, "{}", help.ansi())
            } else {
                write!(out, "{help}")
            }
        }
    };
    match written {
        Ok(()) => EXIT_OK,
        Err(error) => {
            // Nothing more can be done if standard error is gone too.
            drop(writeln!(err, "lookingglass: {error}"));
            EXIT_FAILURE
        }
    }
}

/// `lookingglass version`: one line of text, or one JSON document.
fn version(info: &BuildInfo, json: bool, color: bool, out: &mut dyn Write) -> io::Result<()> {
    if json {
        writeln!(out, "{}", info.json()?)
    } else {
        writeln!(out, "{}", info.line(color))
    }
}

/// Prints what clap had to say and returns the exit code: help that was asked for is success on standard output,
/// and everything else is a usage error on standard error.
fn report(error: &clap::Error, environment: Environment, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let (stream, terminal, code): (&mut dyn Write, bool, u8) = if error.use_stderr() {
        (&mut *err, environment.stderr_terminal, EXIT_USAGE)
    } else {
        (&mut *out, environment.stdout_terminal, EXIT_OK)
    };
    // `--color` was not parsed, or the command line was wrong, so this follows the terminal and `NO_COLOR` alone.
    let rendered = error.render();
    let written = if ColorWhen::Auto.enabled(terminal, environment.no_color) {
        write!(stream, "{}", rendered.ansi())
    } else {
        write!(stream, "{rendered}")
    };
    // A failed write (a closed pipe) leaves nobody to tell.
    drop(written);
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIPE: Environment = Environment {
        stdout_terminal: false,
        stderr_terminal: false,
        no_color: false,
    };
    const TERMINAL: Environment = Environment {
        stdout_terminal: true,
        stderr_terminal: true,
        no_color: false,
    };
    const TERMINAL_NO_COLOR: Environment = Environment {
        no_color: true,
        ..TERMINAL
    };
    const ESC: char = '\u{1b}';

    /// Runs `lookingglass <args>` and returns the exit code, standard output and standard error.
    fn lg(args: &[&str], environment: Environment) -> (u8, String, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            std::iter::once("lookingglass").chain(args.iter().copied()),
            environment,
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).expect("standard output is UTF-8"),
            String::from_utf8(err).expect("standard error is UTF-8"),
        )
    }

    #[test]
    fn the_command_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn version_prints_the_plain_line() {
        let (code, out, err) = lg(&["version"], PIPE);
        assert_eq!(code, EXIT_OK, "version succeeds");
        assert_eq!(out, format!("{}\n", BuildInfo::current().line(false)), "one plain line");
        assert_eq!(err, "", "nothing on standard error");
    }

    #[test]
    fn version_is_coloured_only_on_a_terminal_without_no_color() {
        let (_, on_terminal, _) = lg(&["version"], TERMINAL);
        assert!(on_terminal.contains(ESC), "a terminal gets colour");
        for (what, args, environment) in [
            ("a pipe", &["version"][..], PIPE),
            ("NO_COLOR on a terminal", &["version"][..], TERMINAL_NO_COLOR),
            (
                "--color never on a terminal",
                &["--color", "never", "version"][..],
                TERMINAL,
            ),
            (
                "--color=never after the command",
                &["version", "--color=never"][..],
                TERMINAL,
            ),
        ] {
            let (code, out, _) = lg(args, environment);
            assert_eq!(code, EXIT_OK, "{what}: version succeeds");
            assert!(!out.contains(ESC), "{what}: no escape sequence in {out:?}");
        }
    }

    #[test]
    fn color_always_colours_a_pipe_and_beats_no_color() {
        for environment in [PIPE, Environment { no_color: true, ..PIPE }] {
            let (code, out, _) = lg(&["--color", "always", "version"], environment);
            assert_eq!(code, EXIT_OK, "version succeeds");
            assert!(out.contains(ESC), "--color always colours with {environment:?}");
        }
    }

    #[test]
    fn version_json_is_one_document_and_never_coloured() {
        for args in [
            &["version", "--json"][..],
            &["--json", "version"][..],
            &["--color", "always", "version", "--json"][..],
        ] {
            let (code, out, err) = lg(args, TERMINAL);
            assert_eq!(code, EXIT_OK, "{args:?} succeeds");
            assert_eq!(err, "", "{args:?} writes nothing to standard error");
            assert!(!out.contains(ESC), "{args:?} writes no escape sequence");
            assert_eq!(out.lines().count(), 1, "{args:?} writes one line");
            let value: serde_json::Value = serde_json::from_str(&out).expect("the output is JSON");
            assert_eq!(value["schema"], 1, "{args:?} has the schema");
            assert_eq!(value["version"], env!("CARGO_PKG_VERSION"), "{args:?} has the version");
            assert!(value["build"].is_u64(), "{args:?} has a build number");
        }
    }

    #[test]
    fn no_command_prints_the_help_and_succeeds() {
        let (code, out, err) = lg(&[], PIPE);
        assert_eq!(code, EXIT_OK, "the shell CLI also treats no command as help");
        assert!(
            out.contains("Usage: lookingglass"),
            "the help has a usage line: {out:?}"
        );
        assert!(out.contains("version"), "the help lists version");
        assert!(!out.contains(ESC), "the help into a pipe is plain");
        assert_eq!(err, "", "nothing on standard error");
    }

    #[test]
    fn help_is_success_on_standard_output() {
        for args in [&["--help"][..], &["-h"][..], &["help"][..], &["help", "version"][..]] {
            let (code, out, err) = lg(args, PIPE);
            assert_eq!(code, EXIT_OK, "{args:?} succeeds");
            assert!(out.contains("Usage:"), "{args:?} prints the help");
            assert_eq!(err, "", "{args:?} writes nothing to standard error");
        }
    }

    #[test]
    fn a_usage_error_exits_64_on_standard_error() {
        for args in [
            &["no-such-command"][..],
            &["--no-such-flag"][..],
            &["version", "extra"][..],
            &["--color", "sometimes", "version"][..],
            &["--json"][..],
        ] {
            let (code, out, err) = lg(args, PIPE);
            assert_eq!(code, EXIT_USAGE, "{args:?} is a usage error");
            assert_eq!(out, "", "{args:?} writes nothing to standard output");
            assert!(err.contains("error:"), "{args:?} explains itself: {err:?}");
            assert!(!err.contains(ESC), "{args:?} is plain into a pipe");
        }
    }

    #[test]
    fn a_usage_error_is_coloured_on_a_terminal_only_without_no_color() {
        let (_, _, coloured) = lg(&["no-such-command"], TERMINAL);
        assert!(coloured.contains(ESC), "an error on a terminal is coloured");
        let (_, _, plain) = lg(&["no-such-command"], TERMINAL_NO_COLOR);
        assert!(!plain.contains(ESC), "NO_COLOR keeps the error plain");
    }

    #[test]
    fn a_failed_write_exits_1() {
        /// A stream that refuses every write.
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut err = Vec::new();
        let code = run(["lookingglass", "version"], PIPE, &mut Closed, &mut err);
        assert_eq!(code, EXIT_FAILURE, "a write error is a failure");
        assert!(
            String::from_utf8_lossy(&err).starts_with("lookingglass: "),
            "the failure is reported as the shell CLI reports one"
        );
    }
}
