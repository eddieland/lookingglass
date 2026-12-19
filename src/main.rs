//! The `lookingglass` command line.

use std::env;
use std::io::{self, IsTerminal};
use std::process::ExitCode;

use lookingglass::cli::{self, Environment};
use lookingglass::color::no_color_set;

fn main() -> ExitCode {
    let environment = Environment {
        stdout_terminal: io::stdout().is_terminal(),
        stderr_terminal: io::stderr().is_terminal(),
        no_color: no_color_set(env::var_os("NO_COLOR").as_deref()),
    };
    let code = cli::run(
        env::args_os(),
        environment,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    );
    ExitCode::from(code)
}
