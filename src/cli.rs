//! The command line: what `lookingglass <command>` parses, prints and exits with.
//!
//! The exit codes are the shell CLI's, which tests and habits rely on: 0, 1 for a failure, 64 for a usage error.
//!
//! A reader that closes the pipe (`lookingglass … | head -1`) is not a failure to report. The shell CLI dies of
//! `SIGPIPE` there, silently, and its caller sees 141. Rust ignores that signal and gets a write error instead, so
//! this ends the same way: no message, and exit 141. Any other write error is a failure: a message and exit 1.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};

use clap::builder::styling::{AnsiColor, Color, Style, Styles};
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};

use crate::color::ColorWhen;
use crate::version::BuildInfo;

/// The exit code for success.
pub const EXIT_OK: u8 = 0;
/// The exit code when a command fails.
pub const EXIT_FAILURE: u8 = 1;
/// The exit code for a command line that cannot be understood, as in `sysexits.h` and the shell CLI.
pub const EXIT_USAGE: u8 = 64;
/// The exit code when the reader closed the pipe: 128 + `SIGPIPE`, what a shell reports for the shell CLI.
pub const EXIT_PIPE: u8 = 141;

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
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(error) => return report(&error, color_in(&args), environment, out, err),
    };
    let color = cli.color.enabled(environment.stdout_terminal, environment.no_color);
    let written = match cli.command {
        Some(Command::Version) => version(&BuildInfo::current(), cli.json, color, out),
        None if cli.json => {
            let error = Cli::command().error(ErrorKind::MissingSubcommand, "--json needs a command that supports it");
            return report(&error, cli.color, environment, out, err);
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
    finish(written.and_then(|()| out.flush()), err)
}

/// The exit code after writing a command's output: see the module's note on a closed pipe.
fn finish(written: io::Result<()>, err: &mut dyn Write) -> u8 {
    match written {
        Ok(()) => EXIT_OK,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => EXIT_PIPE,
        Err(error) => {
            // Nothing more can be done if standard error is gone too.
            drop(writeln!(err, "lookingglass: {error}"));
            EXIT_FAILURE
        }
    }
}

/// The `--color` the arguments ask for, read without clap, for when clap stops before it has a [`Cli`] to give:
/// help is such a stop, and so is every usage error. The last `--color WHEN` or `--color=WHEN` before a `--` counts.
/// A value that is not one of the three leaves `auto`, and clap reports it.
fn color_in(args: &[OsString]) -> ColorWhen {
    let mut when = ColorWhen::Auto;
    let mut args = args.iter().skip(1).map(OsString::as_os_str);
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        let value = if arg == "--color" {
            args.next().and_then(OsStr::to_str)
        } else {
            arg.to_str().and_then(|arg| arg.strip_prefix("--color="))
        };
        if let Some(parsed) = value.and_then(|value| ColorWhen::from_str(value, false).ok()) {
            when = parsed;
        }
    }
    when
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
/// and everything else is a usage error on standard error. `color` is the `--color` in force.
fn report(
    error: &clap::Error,
    color: ColorWhen,
    environment: Environment,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let usage = error.use_stderr();
    let (stream, terminal): (&mut dyn Write, bool) = if usage {
        (&mut *err, environment.stderr_terminal)
    } else {
        (&mut *out, environment.stdout_terminal)
    };
    let rendered = error.render();
    let written = if color.enabled(terminal, environment.no_color) {
        write!(stream, "{}", rendered.ansi())
    } else {
        write!(stream, "{rendered}")
    };
    let written = written.and_then(|()| stream.flush());
    if usage {
        // The command line is still wrong if standard error is gone, and nobody is left to tell.
        drop(written);
        EXIT_USAGE
    } else {
        finish(written, err)
    }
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
    fn color_never_keeps_help_and_usage_errors_plain_on_a_terminal() {
        for args in [
            &["--color", "never", "--help"][..],
            &["--color=never", "--help"][..],
            &["--color", "never", "help", "version"][..],
            &["version", "--color", "never", "--help"][..],
            &["--color", "never"][..],
        ] {
            let (code, out, err) = lg(args, TERMINAL);
            assert_eq!(code, EXIT_OK, "{args:?} succeeds");
            assert!(out.contains("Usage:"), "{args:?} prints the help");
            assert!(!out.contains(ESC), "{args:?} writes no escape sequence: {out:?}");
            assert_eq!(err, "", "{args:?} writes nothing to standard error");
        }
        for args in [
            &["--color", "never", "bogus"][..],
            &["bogus", "--color=never"][..],
            &["--color", "never", "--json"][..],
            &["--color", "never", "version", "extra"][..],
            // Twice is clap's error to report; the last one decides how.
            &["--color", "always", "--color", "never", "--help"][..],
        ] {
            let (code, out, err) = lg(args, TERMINAL);
            assert_eq!(code, EXIT_USAGE, "{args:?} is a usage error");
            assert_eq!(out, "", "{args:?} writes nothing to standard output");
            assert!(err.contains("error:"), "{args:?} explains itself: {err:?}");
            assert!(!err.contains(ESC), "{args:?} writes no escape sequence: {err:?}");
        }
    }

    #[test]
    fn color_always_colours_help_and_usage_errors_in_a_pipe() {
        for args in [
            &["--color", "always", "--help"][..],
            &["--color=always", "help", "version"][..],
            &["--color", "always"][..],
        ] {
            let (code, out, _) = lg(args, PIPE);
            assert_eq!(code, EXIT_OK, "{args:?} succeeds");
            assert!(out.contains(ESC), "{args:?} colours the help");
        }
        for args in [
            &["--color", "always", "bogus"][..],
            &["--color", "always", "--json"][..],
            &["--color", "never", "--color", "always", "-h"][..],
        ] {
            let (code, _, err) = lg(args, PIPE);
            assert_eq!(code, EXIT_USAGE, "{args:?} is a usage error");
            assert!(err.contains(ESC), "{args:?} colours the error");
        }
    }

    #[test]
    fn a_color_that_clap_refuses_or_never_sees_changes_nothing() {
        // A value that is not one of the three: clap's error, coloured as the terminal allows.
        let (code, _, err) = lg(&["--color", "sometimes", "--help"], TERMINAL);
        assert_eq!(code, EXIT_USAGE, "an unknown value is a usage error");
        assert!(err.contains(ESC), "and the terminal decides its colour");
        let (_, _, err) = lg(&["--color", "sometimes"], PIPE);
        assert!(!err.contains(ESC), "plain into a pipe");
        // After `--`, `--color` is not the flag.
        let (code, _, err) = lg(&["version", "--", "--color=always"], PIPE);
        assert_eq!(code, EXIT_USAGE, "version takes no argument");
        assert!(!err.contains(ESC), "what follows -- is not read as --color");
        // `--color` as the last word has no value.
        let (code, _, err) = lg(&["--color"], PIPE);
        assert_eq!(code, EXIT_USAGE, "--color needs a value");
        assert!(!err.contains(ESC), "plain into a pipe");
    }

    /// A stream that refuses every write with `kind`.
    struct Refusing(io::ErrorKind);
    impl Write for Refusing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_write_exits_1_with_a_message() {
        for args in [&["version"][..], &["version", "--json"][..], &[][..], &["--help"][..]] {
            let mut err = Vec::new();
            let code = run(
                std::iter::once("lookingglass").chain(args.iter().copied()),
                PIPE,
                &mut Refusing(io::ErrorKind::StorageFull),
                &mut err,
            );
            assert_eq!(code, EXIT_FAILURE, "{args:?}: a write error is a failure");
            assert!(
                String::from_utf8_lossy(&err).starts_with("lookingglass: "),
                "{args:?}: the failure is reported as the shell CLI reports one"
            );
        }
    }

    #[test]
    fn a_closed_pipe_is_quiet_and_exits_141() {
        for args in [&["version"][..], &["version", "--json"][..], &[][..], &["--help"][..]] {
            let mut err = Vec::new();
            let code = run(
                std::iter::once("lookingglass").chain(args.iter().copied()),
                PIPE,
                &mut Refusing(io::ErrorKind::BrokenPipe),
                &mut err,
            );
            assert_eq!(code, EXIT_PIPE, "{args:?}: the reader left");
            assert_eq!(String::from_utf8_lossy(&err), "", "{args:?}: nothing is said about it");
        }
    }

    #[test]
    fn a_usage_error_stays_64_when_standard_error_is_closed() {
        let mut out = Vec::new();
        let code = run(
            ["lookingglass", "bogus"],
            PIPE,
            &mut out,
            &mut Refusing(io::ErrorKind::BrokenPipe),
        );
        assert_eq!(code, EXIT_USAGE, "the command line is still wrong");
    }
}
