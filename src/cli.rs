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

use crate::color::{ColorWhen, paint};
use crate::config::{self, Level, Places};
use crate::control::{Control, Template};
use crate::doctor::DoctorEnv;
use crate::feature;
use crate::handler::Handler;
use crate::releases::{Mark, Releases};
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
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Print the version, the build number and the commit this was built from.
    Version,
    /// Show the service state and each feature's last build. Exit 1 unless the service runs.
    Status,
    /// Check the whole install, one line per check. Exit 1 on any FAIL.
    Doctor,
    /// Build the portal's pages and every feature, or only the features named: one line each. Exit 1 if any
    /// failed. Always a real build: an unchanged fingerprint does not skip it.
    Build {
        /// The features to build.
        features: Vec<String>,
    },
    /// Show the service's last 100 log lines.
    Logs {
        /// Then keep printing what comes next.
        #[arg(short, long)]
        follow: bool,
    },
    /// Read lookingglass.conf.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// For tests and feature scripts.
    #[command(subcommand, hide = true)]
    Debug(DebugCommand),
    /// Serve the portal over HTTP until stopped: run by the supervisor (design/http.md).
    #[command(hide = true)]
    Http,
    /// Run the HTTP server and the rebuild scheduler in the foreground, until TERM or INT. HUP hands the
    /// running service over to a new binary without closing its socket: see `reload`.
    Serve,
    /// Hand the running service over to this binary, without downtime: it must pass `selfcheck` first, or nothing
    /// changes. Waits for the outcome; exit 1 unless the handover is done.
    Reload,
    /// Serve the site this binary would serve, with the live config, on a private socket, and ask it the auth
    /// table and each route. Exit 1 on any FAIL.
    Selfcheck,
    /// Set the box up: the config, the pinned Node, a first build, the service and tailscale serve. Safe to repeat, and
    /// never uses sudo: a step that needs root is printed. Exit 1 unless everything is in place.
    Install,
    /// Remove the service and our tailscale serve handler. The checkout, the config, the state and the logs stay.
    Uninstall,
    /// Start the service.
    Start,
    /// Stop the service.
    Stop,
    /// Restart the service, unless its features would not load. `reload` does it without downtime.
    Restart,
    /// Find and check new releases.
    #[command(subcommand)]
    Update(UpdateCommand),
    /// Render one page template into a file (design/live.md): what a feature's build runs for its pages.
    #[command(hide = true)]
    Render {
        /// The template.
        template: std::path::PathBuf,
        /// The page to write.
        out: std::path::PathBuf,
        /// The route of the page, whose bar link is marked as the current one.
        #[arg(long, default_value = "")]
        route: String,
    },
    /// Regenerate the portal's own pages and assets in the state directory.
    #[command(hide = true)]
    Site,
}

/// `lookingglass config …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum ConfigCommand {
    /// Read lookingglass.conf as data, as the Rust core will, and report every line it refuses and every value
    /// that fails a check. Exit 1 on any failure.
    Check,
}

/// `lookingglass update …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum UpdateCommand {
    /// Ask the releases page for the latest release and check its signature against the keys compiled in, without
    /// downloading the release or changing anything. Exit 1 if no release passes.
    Check,
    /// Download the latest release if it is newer than the running service, check it, and hand the service over to
    /// it without downtime, as `reload` does. Exit 1 if it is refused; nothing newer is not a failure. It becomes
    /// the release a restart starts once it has run for a minute.
    Apply {
        /// Apply it even if it was tried or rejected before.
        #[arg(long)]
        retry: bool,
    },
    /// Hand the service over to the release before the one it runs, and do not apply that one again by itself.
    /// With no earlier applied release left, that is the pinned one.
    Rollback,
}

/// `lookingglass debug …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum DebugCommand {
    /// Print each feature as its feature.toml resolves against the config, as KEY=value lines: lib/features.sh reads
    /// them.
    Features {
        /// Also the features this box has not set up.
        #[arg(long)]
        all: bool,
    },
    /// The parts of `install`.
    #[command(subcommand)]
    Service(ServiceCommand),
    /// Watch the service while an update settles, and stop it if it freezes: `serve` starts this before a handover.
    WatchUpdate {
        /// The service.
        pid: String,
        /// The release it is about to run.
        binary: std::path::PathBuf,
    },
    /// Build one feature as the scheduler does and print the result word; exit as `lg_feature_build` returns.
    BuildFeature {
        /// The feature.
        name: String,
        /// Build even when the fingerprint is unchanged.
        #[arg(long)]
        force: bool,
    },
}

/// The parts of `install`, for tests/ops.sh and service/README.md.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum ServiceCommand {
    /// Write a unit file for this checkout and load nothing.
    Render {
        /// The file to write.
        out: std::path::PathBuf,
        /// Which one.
        template: Template,
    },
    /// Write the unit file and start the service.
    Install,
    /// Stop the service and delete the unit file.
    Remove,
    /// Print the state and the pid.
    State,
    /// Set the tailscale serve handler up.
    Handler,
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
/// The places come from this process's environment.
pub fn run<I, T>(args: I, environment: Environment, out: &mut dyn Write, err: &mut dyn Write) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    run_in(args, environment, &Places::from_process(), out, err)
}

/// [`run`], with the places given.
pub fn run_in<I, T>(args: I, environment: Environment, places: &Places, out: &mut dyn Write, err: &mut dyn Write) -> u8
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
        Some(Command::Status) => return coded(status(places, cli.json, color, out, err), err),
        Some(Command::Doctor) => return coded(doctor(places, cli.json, color, out, err), err),
        Some(Command::Http) => return http(places, err),
        Some(Command::Serve) => return serve(places, err),
        Some(Command::Reload) => return coded(reload(places, out, err), err),
        Some(Command::Selfcheck) => return selfcheck(places, out, err),
        Some(Command::Install) => return install(places, out),
        Some(Command::Uninstall) => return uninstall(places, out),
        Some(Command::Start | Command::Stop | Command::Restart) => return control(places, cli.command.as_ref(), out),
        Some(Command::Debug(DebugCommand::Service(command))) => return debug_service(places, &command, out),
        Some(Command::Update(UpdateCommand::Apply { .. } | UpdateCommand::Rollback)) if cli.json => {
            let error = Cli::command().error(ErrorKind::ArgumentConflict, "only update check has --json");
            return report(&error, cli.color, environment, out, err);
        }
        Some(Command::Update(UpdateCommand::Apply { retry })) => {
            return coded(update_apply(places, retry, out, err), err);
        }
        Some(Command::Update(UpdateCommand::Rollback)) => return coded(update_rollback(places, out, err), err),
        Some(Command::Update(UpdateCommand::Check)) => return coded(update_check(cli.json, color, out), err),
        Some(Command::Render {
            template,
            out: page,
            route,
        }) => return render(places, &template, &page, &route, err),
        Some(Command::Site) => return site(places, err),
        Some(Command::Logs { .. }) if cli.json => {
            let error = Cli::command().error(ErrorKind::ArgumentConflict, "logs has no --json");
            return report(&error, cli.color, environment, out, err);
        }
        Some(Command::Logs { follow }) => {
            return coded(
                crate::status::logs(&places.service, &places.root(), follow, out, err),
                err,
            );
        }
        Some(Command::Config(ConfigCommand::Check)) => {
            return coded(config_check(places, cli.json, color, out, err), err);
        }
        Some(Command::Debug(DebugCommand::Features { all })) => {
            return coded(debug_features(places, all, cli.json, out, err), err);
        }
        Some(Command::Debug(DebugCommand::WatchUpdate { pid, binary })) => {
            return match config::load(places) {
                Ok(config) => crate::watcher::run(&config, &pid, &binary),
                Err(error) => fail(err, &error.to_string()),
            };
        }
        Some(Command::Debug(DebugCommand::BuildFeature { name, force })) => {
            return coded(build_feature(places, &name, force, out, err), err);
        }
        Some(Command::Build { features }) => return coded(build(places, &features, out, err), err),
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

/// [`finish`] for a command that decides its own exit code.
fn coded(result: io::Result<u8>, err: &mut dyn Write) -> u8 {
    match result {
        Ok(code) => code,
        Err(error) => finish(Err(error), err),
    }
}

/// `lookingglass config check`: the file's problems, one a line, then a count; or one JSON document.
fn config_check(places: &Places, json: bool, color: bool, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let checked = match config::check(places) {
        Ok(checked) => checked,
        Err(error) => {
            writeln!(err, "lookingglass: {error}")?;
            return Ok(EXIT_FAILURE);
        }
    };
    let failed = checked.problems.iter().any(|p| p.level == Level::Fail);
    if json {
        writeln!(
            out,
            "{}",
            serde_json::to_string(&checked.report()).map_err(io::Error::other)?
        )?;
    } else {
        let (mut ok, mut warn, mut fail) = (0, 0, 0);
        let mut line = |out: &mut dyn Write, level: &str, text: &str| -> io::Result<()> {
            let style = match level {
                "ok" => {
                    ok += 1;
                    Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green)))
                }
                "warn" => {
                    warn += 1;
                    Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)))
                }
                _ => {
                    fail += 1;
                    Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red))).bold()
                }
            };
            writeln!(
                out,
                "{}{:pad$}{text}",
                paint(level, style, color),
                "",
                pad = 6 - level.len()
            )
        };
        line(
            out,
            "ok",
            &format!(
                "read {}: {} lines, {} keys set",
                checked.path.display(),
                checked.lines,
                checked.keys
            ),
        )?;
        for problem in &checked.problems {
            let level = if problem.level == Level::Fail { "FAIL" } else { "warn" };
            line(out, level, &problem.to_string())?;
        }
        if !failed {
            line(out, "ok", "every value passes the checks lib/config.sh makes")?;
        }
        writeln!(out, "config check: {ok} ok, {warn} warn, {fail} FAIL")?;
    }
    Ok(if failed { EXIT_FAILURE } else { EXIT_OK })
}

/// Runs `act` with this checkout's service.
fn with_control<T>(places: &Places, act: impl FnOnce(&Control<'_>, &DoctorEnv) -> T) -> T {
    let root = places.root();
    let env = DoctorEnv::from_process(root.clone());
    let control = Control {
        service: &places.service,
        root: &root,
        env: &env,
    };
    act(&control, &env)
}

const fn exit(done: bool) -> u8 {
    if done { EXIT_OK } else { EXIT_FAILURE }
}

/// `lookingglass start`, `stop` and `restart`. Only `restart` reads the config: a service that crash-loops on a bad
/// one must still be stoppable.
fn control(places: &Places, command: Option<&Command>, out: &mut dyn Write) -> u8 {
    with_control(places, |control, _| {
        exit(
            match command {
                Some(Command::Start) => control.start(out),
                Some(Command::Stop) => control.stop(out),
                _ => control.restart(loaded(places).map(|_| ()), out),
            }
            .is_ok(),
        )
    })
}

/// `lookingglass debug service …`.
fn debug_service(places: &Places, command: &ServiceCommand, out: &mut dyn Write) -> u8 {
    with_control(places, |control, env| match command {
        ServiceCommand::Render { out: file, template } => {
            let Ok(text) = control.render(*template) else {
                return EXIT_FAILURE;
            };
            match std::fs::write(file, text) {
                Ok(()) => EXIT_OK,
                Err(error) => {
                    crate::build::log(&format!("cannot write {}: {error}", file.display()));
                    EXIT_FAILURE
                }
            }
        }
        ServiceCommand::Install => exit(control.install().is_ok()),
        ServiceCommand::Remove => exit(control.remove().is_ok()),
        ServiceCommand::State => {
            let (state, pid) = places.service.state();
            let pid = pid.map_or_else(|| "-".to_owned(), |pid| pid.to_string());
            let _ignored = writeln!(out, "{} {pid}", state.word());
            EXIT_OK
        }
        ServiceCommand::Handler => match config::load(places) {
            Ok(config) => Handler {
                config: &config,
                env,
                control,
            }
            .setup(out)
            .code(),
            Err(error) => {
                crate::build::log(&error.to_string());
                EXIT_FAILURE
            }
        },
    })
}

/// The steps of `install` that this module has the parts for.
struct InstallSteps<'a> {
    places: &'a Places,
}

impl InstallSteps<'_> {
    /// The tests' stand-in for the steps that download and build: `LG_INSTALL_STEPS tools|build`.
    fn stand_in(step: &str, out: &mut dyn Write) -> Option<bool> {
        let program = std::env::var_os("LG_INSTALL_STEPS").filter(|v| !v.is_empty())?;
        let ran = crate::process::run(program, &[step]);
        let _ignored = write!(out, "{}", ran.as_ref().map_or("", |ran| &ran.stdout));
        Some(ran.is_some_and(|ran| ran.success))
    }
}

impl crate::install::Steps for InstallSteps<'_> {
    fn tools(&self, out: &mut dyn Write) -> Result<(), String> {
        if Self::stand_in("tools", out).is_some() {
            return Ok(());
        }
        crate::update::fetch_node(&self.places.share_path(), &cache_path(self.places))?;
        let _ignored = writeln!(out, "{}", BuildInfo::current().line(false));
        let versions = crate::doctor::Versions::read(&self.places.share_path());
        let _ignored = writeln!(out, "node {}", versions.get("LG_NODE_VERSION").unwrap_or("unknown"));
        Ok(())
    }

    fn build(&self, out: &mut dyn Write) -> bool {
        Self::stand_in("build", out)
            .unwrap_or_else(|| matches!(build(self.places, &[], out, &mut io::stderr()), Ok(EXIT_OK)))
    }

    fn doctor(&self, out: &mut dyn Write) -> bool {
        matches!(doctor(self.places, false, false, out, &mut io::stderr()), Ok(EXIT_OK))
    }
}

/// `lookingglass install`.
fn install(places: &Places, out: &mut dyn Write) -> u8 {
    with_control(places, |control, env| {
        exit(crate::install::install(
            places,
            env,
            control,
            &InstallSteps { places },
            out,
        ))
    })
}

/// `lookingglass uninstall`.
fn uninstall(places: &Places, out: &mut dyn Write) -> u8 {
    with_control(places, |control, env| {
        exit(crate::install::uninstall(places, env, control, out))
    })
}

/// `lookingglass update check`: this binary's build, the latest release once it has passed the checks, and whether
/// it is newer; or one JSON document. Reads no config: an admin account can run it too.
fn update_check(json: bool, color: bool, out: &mut dyn Write) -> io::Result<u8> {
    use crate::update;
    let running = BuildInfo::current().build;
    let latest = update::keys().and_then(|keys| update::Source::from_env()?.latest(&keys, update::TARGET));
    let report = update::Report::new(running, latest);
    if json {
        writeln!(out, "{}", serde_json::to_string(&report).map_err(io::Error::other)?)?;
    } else {
        let ok = paint("ok", Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green))), color);
        writeln!(out, "{ok}    this binary is build {running}")?;
        match (&report.latest, &report.error) {
            (Some(release), _) => {
                writeln!(
                    out,
                    concat!(
                        "{}    the latest release is build {} (commit {}), signed by a committed key, ",
                        "with a tarball for {}"
                    ),
                    ok,
                    release.build,
                    release.commit.get(..7).unwrap_or(&release.commit),
                    update::TARGET
                )?;
                if report.newer {
                    writeln!(out, "update check: build {} is newer than this binary", release.build)?;
                } else {
                    writeln!(out, "update check: nothing newer than this binary")?;
                }
            }
            (None, error) => {
                let fail = paint(
                    "FAIL",
                    Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red))).bold(),
                    color,
                );
                writeln!(out, "{fail}  {}", error.as_deref().unwrap_or("no release"))?;
                writeln!(out, "update check: no release passed the checks")?;
            }
        }
    }
    Ok(if report.latest.is_some() { EXIT_OK } else { EXIT_FAILURE })
}

/// The config and the features that are on, or the message that stops a command.
///
/// An applied release whose `share/` is missing or from another build stops here, so its selfcheck refuses it.
fn loaded(places: &Places) -> Result<(config::Config, Vec<feature::Feature>), String> {
    if let Some(share) = &places.share
        && !std::fs::read_to_string(share.join(crate::update::SHARE_STAMP))
            .is_ok_and(|stamp| stamp.trim_end() == BuildInfo::current().line(false))
    {
        return Err(format!("{} is not from this build", share.display()));
    }
    let config = config::load(places).map_err(|error| error.to_string())?;
    let features = feature::discover(&places.features_path(), &config, false).map_err(|error| error.to_string())?;
    Ok((config, features))
}

/// `LG_CACHE`, or `.cache` in the checkout: Node and Quartz, by version, for every release.
fn cache_path(places: &Places) -> std::path::PathBuf {
    std::env::var_os("LG_CACHE")
        .filter(|v| !v.is_empty())
        .map_or_else(|| places.root().join(".cache"), std::path::PathBuf::from)
}

/// What the builds see beyond this process's environment: the paths, the config's keys and the pins, and the
/// pinned Node first on `PATH`, as `lg_load_config` and `lg_tools_ensure` export them for the shell's builds.
fn build_env(places: &Places, config: &config::Config) -> Vec<(OsString, OsString)> {
    let root = places.root();
    let cache = cache_path(places);
    let bin = std::env::var_os("LG_BIN")
        .filter(|v| !v.is_empty())
        .map_or_else(|| root.join(".bin"), std::path::PathBuf::from);
    let mut env: Vec<(OsString, OsString)> = vec![
        // Where the feature scripts find lib/ and site/. The paths that are the checkout's own are all named below.
        ("LG_ROOT".into(), places.share_path().into()),
        ("LG_CONF".into(), places.conf_path().into()),
        ("LG_STATE".into(), config.state().into()),
        ("LG_CACHE".into(), cache.clone().into()),
        ("LG_BIN".into(), bin.into()),
    ];
    env.extend(config.iter().map(|(key, value)| (key.into(), value.into())));
    // The builds render their pages with this binary (lib/site.sh), unless the shell's caller named one.
    if std::env::var_os("LG_RELEASE_BIN").is_none_or(|v| v.is_empty())
        && let Ok(me) = std::env::current_exe()
    {
        env.push(("LG_RELEASE_BIN".into(), me.into()));
    }
    let versions = crate::doctor::Versions::read(&places.share_path());
    for key in ["LG_NODE_VERSION", "LG_QUARTZ_TAG", "LG_QUARTZ_SHA"] {
        if let Some(value) = versions.get(key) {
            env.push((key.into(), value.into()));
        }
    }
    let node = crate::doctor::pinned_node(&cache, versions.get("LG_NODE_VERSION").unwrap_or_default());
    if let Some(node) = node {
        if let Some(dir) = node.parent() {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut joined = OsString::from(dir);
            joined.push(":");
            joined.push(path);
            env.push(("PATH".into(), joined));
        }
        env.push(("LG_NODE".into(), node.into()));
    }
    env
}

/// The feature called `name`, on or not, or `None` with the reason on standard error.
fn feature_named(places: &Places, config: &config::Config, name: &str) -> Option<feature::Feature> {
    let path = places.features_path().join(name).join("feature.toml");
    let valid = !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !valid {
        crate::build::log(&format!(
            "'{name}' is not a feature name (lower-case letters, digits and '-', starting with a letter)"
        ));
        return None;
    }
    match feature::load(&path, name, config) {
        Ok(feature) => Some(feature),
        Err(error) => {
            crate::build::log(&error.to_string());
            None
        }
    }
}

/// `lookingglass debug build-feature NAME [--force]`.
fn build_feature(places: &Places, name: &str, force: bool, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let config = match config::load(places) {
        Ok(config) => config,
        Err(error) => {
            writeln!(err, "lookingglass: {error}")?;
            return Ok(EXIT_FAILURE);
        }
    };
    crate::build::abort_on_signals();
    let builder = crate::build::Builder::new(&config, &places.features_path(), build_env(places, &config));
    let outcome = feature_named(places, &config, name)
        .map_or(crate::build::Outcome::Invalid, |feature| builder.build(&feature, force));
    writeln!(out, "{}", outcome.word())?;
    Ok(outcome.code())
}

/// `lookingglass build [FEATURE…]`: the shell's lines, one per feature, and the portal's pages first when no
/// feature is named.
fn build(places: &Places, names: &[String], out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let config = match config::load(places) {
        Ok(config) => config,
        Err(error) => {
            writeln!(err, "lookingglass: {error}")?;
            return Ok(EXIT_FAILURE);
        }
    };
    let mut failed = false;
    let mut names = names.to_vec();
    if names.is_empty() {
        let features = match feature::discover(&places.features_path(), &config, false) {
            Ok(features) => features,
            Err(error) => {
                writeln!(err, "lookingglass: {error}")?;
                return Ok(EXIT_FAILURE);
            }
        };
        let site = match crate::render::site(&places.share_path(), config.state(), &config, &features) {
            Ok(()) => true,
            Err(error) => {
                crate::build::log(&format!("could not generate the portal pages: {error}"));
                false
            }
        };
        writeln!(out, "{:<5} site", if site { "ok" } else { "FAIL" })?;
        failed |= !site;
        names = features.iter().map(|f| f.name.clone()).collect();
    }
    crate::build::abort_on_signals();
    let builder = crate::build::Builder::new(&config, &places.features_path(), build_env(places, &config));
    for name in &names {
        let feature = feature_named(places, &config, name);
        let outcome = feature
            .as_ref()
            .map_or(crate::build::Outcome::Invalid, |feature| builder.build(feature, true));
        let state = crate::status::build_of(config.state(), name);
        match outcome {
            crate::build::Outcome::Built | crate::build::Outcome::Skipped => {
                let unit = state.count_unit.as_deref().unwrap_or("items");
                let counted = state
                    .count
                    .map_or_else(String::new, |count| format!("  {count} {unit}"));
                writeln!(out, "{:<5} {name}{counted}", "ok")?;
            }
            crate::build::Outcome::Failed => writeln!(
                out,
                "{:<5} {name}  {} (log: {})",
                "FAIL",
                state.reason.as_deref().unwrap_or_default(),
                config.state().join("build").join(format!("{name}.log")).display()
            )?,
            crate::build::Outcome::Busy => writeln!(out, "{:<5} {name}  another build is running", "FAIL")?,
            crate::build::Outcome::Invalid => writeln!(out, "{:<5} {name}  invalid or missing feature.toml", "FAIL")?,
        }
        failed |= outcome.code() != 0;
    }
    Ok(if failed { EXIT_FAILURE } else { EXIT_OK })
}

/// `lookingglass http`: serve until a stop signal. Exit 1 when the config, the features or the listener fail.
fn http(places: &Places, err: &mut dyn Write) -> u8 {
    let (config, features) = match loaded(places) {
        Ok(loaded) => loaded,
        Err(message) => return fail(err, &message),
    };
    let listen = match crate::web::Listen::from_config(&config) {
        Ok(listen) => listen,
        Err(message) => return fail(err, &message),
    };
    match crate::web::run(crate::web::Site::new(&config, &features), &listen) {
        Ok(()) => EXIT_OK,
        Err(error) => fail(err, &error.to_string()),
    }
}

/// `lookingglass serve`: the scheduler and the server in one process (src/serve.rs).
fn serve(places: &Places, err: &mut dyn Write) -> u8 {
    let (config, features) = match loaded(places) {
        Ok(loaded) => loaded,
        Err(message) => return fail(err, &message),
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return fail(err, &format!("cannot find this program: {error}")),
    };
    let setup = crate::serve::Setup {
        root: places.share_path(),
        exe,
        env: build_env(places, &config),
        releases: releases(places),
        cache: cache_path(places),
        log: (places.service.kind() == crate::service::Kind::Launchd).then(|| places.service.log_file()),
    };
    crate::serve::run(&config, &features, &setup)
}

/// `lookingglass selfcheck`: [`crate::probe::selfcheck`].
fn selfcheck(places: &Places, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    match loaded(places) {
        Ok((config, features)) => crate::probe::selfcheck(&config, &features, out),
        Err(message) => fail(err, &message),
    }
}

/// How long `reload` waits for the outcome: the builds' drain, the selfcheck and the new process's probe, with room.
const RELOAD_WAIT: std::time::Duration = std::time::Duration::from_secs(150);

/// `lookingglass reload`: hands the running `serve` over to this binary.
fn reload(places: &Places, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let config = match config::load(places) {
        Ok(config) => config,
        Err(error) => return Ok(fail(err, &error.to_string())),
    };
    let pid = match running_serve(config.state(), "reload") {
        Ok(pid) => pid,
        Err(message) => return Ok(fail(err, &message)),
    };
    match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(me) => hand_over(config.state(), &pid, &me, out, err),
        Err(error) => Ok(fail(err, &format!("cannot find this program: {error}"))),
    }
}

/// `lookingglass update apply`: the latest release, if it is newer than the build `serve` runs, unpacked under
/// `releases/` and handed over to.
fn update_apply(places: &Places, retry: bool, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    use crate::update;
    let config = match config::load(places) {
        Ok(config) => config,
        Err(error) => return Ok(fail(err, &error.to_string())),
    };
    let state = config.state();
    let pid = match running_serve(state, "update") {
        Ok(pid) => pid,
        Err(message) => return Ok(fail(err, &message)),
    };
    if !is_service_account(state) {
        return Ok(fail(err, "only the account that runs the service can update it"));
    }
    // The build the service runs, not this binary's: the shim runs the pinned release, which an applied one is
    // ahead of, and comparing with the pin would let an older signed release replace a newer running one.
    let Some(running) = crate::serve::program(&pid).and_then(|program| update::running_build(&program)) else {
        return Ok(fail(
            err,
            &format!(
                "cannot tell which build serve (pid {pid}) runs, so nothing can be called newer: restart it first"
            ),
        ));
    };
    let source = match update::Source::from_env() {
        Ok(source) => source,
        Err(error) => return Ok(fail(err, &error.to_string())),
    };
    let release = match update::keys().and_then(|keys| source.latest(&keys, update::TARGET)) {
        Ok(release) => release,
        Err(error) => return Ok(fail(err, &error.to_string())),
    };
    if release.build <= running {
        writeln!(
            out,
            "serve runs build {running}, and the latest release is build {}: nothing to apply",
            release.build
        )?;
        return Ok(EXIT_OK);
    }
    let releases = releases(places);
    match releases.mark_of(release.build) {
        Some(_) if retry => releases.unmark(release.build),
        Some(mark) => {
            let why = match mark {
                Mark::Tried => "was tried and did not keep running",
                Mark::Rejected => "was rejected: it kept crashing, could not be run or was rolled back",
            };
            return Ok(fail(
                err,
                &format!(
                    "build {} {why}; `update apply --retry` applies it anyway",
                    release.build
                ),
            ));
        }
        None => {}
    }
    let binary = match source.stage(&release, releases.dir()) {
        Ok(binary) => binary,
        Err(error) => return Ok(fail(err, &error.to_string())),
    };
    writeln!(out, "build {} is signed, checked and unpacked", release.build)?;
    if let Err(message) = update::fetch_node(&binary.with_file_name("share"), &cache_path(places)) {
        return Ok(fail(err, &message));
    }
    hand_over(state, &pid, &binary, out, err)
}

/// `lookingglass update rollback`: rejects the applied release `serve` runs, points `current` at the one before it, or
/// at none for the pinned release, and hands over to that. Nothing is downloaded.
fn update_rollback(places: &Places, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let config = match config::load(places) {
        Ok(config) => config,
        Err(error) => return Ok(fail(err, &error.to_string())),
    };
    let state = config.state();
    let pid = match running_serve(state, "roll back") {
        Ok(pid) => pid,
        Err(message) => return Ok(fail(err, &message)),
    };
    if !is_service_account(state) {
        return Ok(fail(err, "only the account that runs the service can roll it back"));
    }
    let Some((releases, running)) = crate::serve::program(&pid).and_then(|program| Releases::of(&program)) else {
        return Ok(fail(
            err,
            "serve runs the pinned release, not an applied one: there is nothing to roll back",
        ));
    };
    // The pin is the checkout's, not the one in this release's own share/.
    let versions = crate::doctor::Versions::read(&places.root());
    let pin = versions
        .get("LG_RELEASE_BUILD")
        .and_then(|build| build.parse().ok())
        .unwrap_or(0);
    let before = releases.before(running, pin);
    let target = before.map_or_else(
        || crate::doctor::pinned_release(&cache_path(places), pin),
        |build| Some(releases.binary(build)),
    );
    let Some(target) = target.filter(|target| crate::process::executable(target)) else {
        return Ok(fail(
            err,
            &format!("there is no release to go back to: build {pin}, the pinned one, is not installed"),
        ));
    };
    // First, so that whatever becomes of the handover, a restart starts the earlier release.
    if let Err(error) = releases
        .mark(running, Mark::Rejected)
        .and_then(|()| releases.point(before))
    {
        return Ok(fail(
            err,
            &format!("cannot write in {}: {error}", releases.dir().display()),
        ));
    }
    writeln!(
        out,
        "build {running} is rejected; going back to build {}",
        before.unwrap_or(pin)
    )?;
    hand_over(state, &pid, &target, out, err)
}

/// `LG_RELEASES`, or `releases/` in the checkout.
fn releases(places: &Places) -> Releases {
    Releases::new(
        std::env::var_os("LG_RELEASES")
            .filter(|v| !v.is_empty())
            .map_or_else(|| places.root().join("releases"), std::path::PathBuf::from),
    )
}

/// Whether this account runs the service: its pid file is that account's alone to write.
fn is_service_account(state: &std::path::Path) -> bool {
    std::fs::OpenOptions::new()
        .append(true)
        .open(state.join("serve.pid"))
        .is_ok()
}

/// The pid of the `serve` that owns `state`, if it runs and hands over on HUP; else why it cannot be asked to.
fn running_serve(state: &std::path::Path, verb: &str) -> Result<String, String> {
    let pid = std::fs::read_to_string(state.join("serve.pid")).map_or_default(|text| text.trim().to_owned());
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("serve is not running: there is nothing to {verb}"));
    }
    if !crate::serve::hands_over_on_hup(&pid) {
        return Err(format!(
            "serve (pid {pid}) is not this binary's, and only this binary's hands over: restart it instead"
        ));
    }
    Ok(pid)
}

/// Names `candidate` in `<state>/reload.candidate`, sends HUP to `serve` and waits for `<state>/reload.result`.
fn hand_over(
    state: &std::path::Path,
    pid: &str,
    candidate: &std::path::Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<u8> {
    let result = state.join("reload.result");
    let _ignored = std::fs::remove_file(&result);
    let named = state.join("reload.candidate");
    if let Err(error) = std::fs::write(&named, format!("{}\n", candidate.display())) {
        return Ok(fail(
            err,
            &format!(
                "cannot write {}: {error}; only the account that runs the service can reload it",
                named.display()
            ),
        ));
    }
    let sent = crate::process::run("kill", &["-s", "HUP", pid]).is_some_and(|ran| ran.success);
    if !sent {
        let _ignored = std::fs::remove_file(&named);
        return Ok(fail(
            err,
            &format!("cannot signal serve (pid {pid}); only the account that runs the service can reload it"),
        ));
    }
    writeln!(out, "handing serve (pid {pid}) over to {}", candidate.display())?;
    let deadline = std::time::Instant::now() + RELOAD_WAIT;
    loop {
        if let Ok(text) = std::fs::read_to_string(&result)
            && text.ends_with('\n')
        {
            let text = text.trim();
            writeln!(out, "{text}")?;
            return Ok(if text.starts_with("ok") { EXIT_OK } else { EXIT_FAILURE });
        }
        if std::time::Instant::now() >= deadline {
            writeln!(
                out,
                "no outcome after {} s: see `lookingglass logs`",
                RELOAD_WAIT.as_secs()
            )?;
            return Ok(EXIT_FAILURE);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// `lookingglass render TEMPLATE OUT [--route ROUTE]`: the partials are the portal's, in `site/templates`.
fn render(places: &Places, template: &std::path::Path, page: &std::path::Path, route: &str, err: &mut dyn Write) -> u8 {
    let (config, features) = match loaded(places) {
        Ok(loaded) => loaded,
        Err(message) => return fail(err, &message),
    };
    let values = crate::render::Values::new(&config, &features, route);
    let partials = places.share_path().join("site/templates");
    match crate::render::render_to(template, &partials, &values, page) {
        Ok(()) => EXIT_OK,
        Err(error) => fail(err, &error.to_string()),
    }
}

/// `lookingglass site`: `<state>/site` from `site/`.
fn site(places: &Places, err: &mut dyn Write) -> u8 {
    let (config, features) = match loaded(places) {
        Ok(loaded) => loaded,
        Err(message) => return fail(err, &message),
    };
    match crate::render::site(&places.share_path(), config.state(), &config, &features) {
        Ok(()) => EXIT_OK,
        Err(error) => fail(err, &format!("could not generate the portal pages: {error}")),
    }
}

fn fail(err: &mut dyn Write, message: &str) -> u8 {
    let _ignored = writeln!(err, "lookingglass: {message}");
    EXIT_FAILURE
}

/// `lookingglass doctor`: the shell's lines, or one JSON document. Exit 1 on any FAIL.
fn doctor(places: &Places, json: bool, color: bool, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let (config, features) = match loaded(places) {
        Ok(loaded) => loaded,
        Err(message) => {
            writeln!(err, "lookingglass: {message}")?;
            return Ok(EXIT_FAILURE);
        }
    };
    let env = DoctorEnv::from_process(places.root());
    let report = crate::doctor::run(&config, &features, &places.service, &env);
    if json {
        writeln!(out, "{}", serde_json::to_string(&report).map_err(io::Error::other)?)?;
    } else {
        report.write_text(color, out)?;
    }
    Ok(if report.fail == 0 { EXIT_OK } else { EXIT_FAILURE })
}

/// `lookingglass status`: the shell's lines, or one JSON document. Exit 1 unless the service runs.
fn status(places: &Places, json: bool, color: bool, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let (config, features) = match loaded(places) {
        Ok(loaded) => loaded,
        Err(message) => {
            writeln!(err, "lookingglass: {message}")?;
            return Ok(EXIT_FAILURE);
        }
    };
    let report = crate::status::report(&config, &features, &places.service);
    if json {
        writeln!(out, "{}", serde_json::to_string(&report).map_err(io::Error::other)?)?;
    } else {
        crate::status::write_text(&report, &config, color, out)?;
    }
    Ok(if report.service.state == crate::service::State::Running {
        EXIT_OK
    } else {
        EXIT_FAILURE
    })
}

/// `lookingglass debug features`: each feature's values as `KEY=value` lines, a blank line between features; or one
/// JSON document.
fn debug_features(places: &Places, all: bool, json: bool, out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let features = config::load(places)
        .map_err(|error| error.to_string())
        .and_then(|config| feature::discover(&places.features_path(), &config, all).map_err(|error| error.to_string()));
    let features = match features {
        Ok(features) => features,
        Err(message) => {
            writeln!(err, "lookingglass: {message}")?;
            return Ok(EXIT_FAILURE);
        }
    };
    if json {
        let document = serde_json::json!({ "schema": 1, "features": features });
        writeln!(out, "{document}")?;
    } else {
        for (index, feature) in features.iter().enumerate() {
            if index > 0 {
                writeln!(out)?;
            }
            for line in feature.manifest_lines() {
                writeln!(out, "{line}")?;
            }
        }
    }
    Ok(EXIT_OK)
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

    /// Runs `lookingglass <args>` with the config `text` and the repository's features.
    fn lg_conf(args: &[&str], text: &str, environment: Environment) -> (u8, String, String) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let conf = dir.path().join("lookingglass.conf");
        std::fs::write(&conf, text).expect("the config is written");
        let places = Places {
            home: Some("/home/portal".into()),
            root: Some(env!("CARGO_MANIFEST_DIR").into()),
            conf: Some(conf),
            state: Some(dir.path().join(".run")),
            ..Places::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_in(
            std::iter::once("lookingglass").chain(args.iter().copied()),
            environment,
            &places,
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).expect("standard output is UTF-8"),
            String::from_utf8(err).expect("standard error is UTF-8"),
        )
    }

    const GOOD: &str = "ALLOWED_LOGINS=a@example.com\n";
    const BAD: &str = "ALLOWED_LOGINS=*\nVAULT_PATH=$HOME/v\nFOO=1\n";

    #[test]
    fn config_check_passes_a_good_file() {
        let (code, out, err) = lg_conf(&["config", "check"], GOOD, PIPE);
        assert_eq!(code, EXIT_OK, "a good config passes");
        assert_eq!(err, "", "nothing on standard error");
        assert!(out.starts_with("ok    read "), "it says what it read: {out:?}");
        assert!(
            out.ends_with("config check: 2 ok, 0 warn, 0 FAIL\n"),
            "and counts: {out:?}"
        );
    }

    #[test]
    fn config_check_lists_every_problem_and_fails() {
        let (code, out, _) = lg_conf(&["config", "check"], BAD, PIPE);
        assert_eq!(code, EXIT_FAILURE, "a refused line fails");
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[1].starts_with("FAIL  line 2: VAULT_PATH: '$' is refused"),
            "{out}"
        );
        assert!(lines[2].starts_with("warn  line 3: FOO is not a key"), "{out}");
        assert!(lines[3].starts_with("FAIL  ALLOWED_LOGINS in "), "{out}");
        assert_eq!(lines[4], "config check: 1 ok, 1 warn, 2 FAIL", "{out}");
    }

    #[test]
    fn config_check_colours_only_a_terminal() {
        let (_, coloured, _) = lg_conf(&["config", "check"], BAD, TERMINAL);
        assert!(coloured.contains(ESC), "a terminal is coloured");
        for (args, environment) in [
            (&["--color", "never", "config", "check"][..], TERMINAL),
            (&["config", "check"][..], TERMINAL_NO_COLOR),
            (&["config", "check"][..], PIPE),
            (&["config", "check", "--json"][..], TERMINAL),
        ] {
            let (_, out, _) = lg_conf(args, BAD, environment);
            assert!(!out.contains(ESC), "{args:?}: no escape sequence in {out:?}");
        }
    }

    #[test]
    fn config_check_json_is_one_document() {
        let (code, out, _) = lg_conf(&["config", "check", "--json"], BAD, PIPE);
        assert_eq!(code, EXIT_FAILURE, "still a failure");
        assert_eq!(out.lines().count(), 1, "one line");
        let value: serde_json::Value = serde_json::from_str(&out).expect("JSON");
        assert_eq!(value["schema"], 1, "the schema");
        assert_eq!(value["ok"], false, "not ok");
        assert_eq!(value["problems"][0]["level"], "fail", "the first problem fails");
        assert_eq!(value["problems"][0]["line"], 2, "on line 2");
    }

    #[test]
    fn config_check_without_a_file_says_so() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let places = Places {
            home: Some("/h".into()),
            conf: Some("/nonexistent/lookingglass.conf".into()),
            ..Places::default()
        };
        let code = run_in(["lookingglass", "config", "check"], PIPE, &places, &mut out, &mut err);
        assert_eq!(code, EXIT_FAILURE, "no file is a failure");
        assert!(
            String::from_utf8_lossy(&err).starts_with("lookingglass: no config at /nonexistent/lookingglass.conf"),
            "the shell core's message"
        );
    }

    #[test]
    fn debug_features_prints_the_manifest_values() {
        let (code, out, err) = lg_conf(&["debug", "features"], GOOD, PIPE);
        assert_eq!((code, err.as_str()), (EXIT_OK, ""), "it succeeds");
        assert!(out.starts_with("NAME=notes\nROUTE=/notes\n"), "notes first: {out}");
        assert!(!out.contains("NAME=tofu"), "tofu is off without TOFU_DROP_DIR");
        let (_, all, _) = lg_conf(&["debug", "features", "--all"], GOOD, PIPE);
        assert!(all.contains("NAME=tofu\n"), "--all lists it");
        assert!(all.contains("ENABLED=no"), "as off");
        let (_, json, _) = lg_conf(&["debug", "features", "--json"], GOOD, PIPE);
        let value: serde_json::Value = serde_json::from_str(&json).expect("JSON");
        assert_eq!(value["features"][0]["name"], "notes", "the JSON has the features");
        let (code, _, err) = lg_conf(&["debug", "features"], BAD, PIPE);
        assert_eq!(code, EXIT_FAILURE, "a bad config stops it");
        assert!(err.contains("line 2: VAULT_PATH"), "with the first problem: {err}");
    }

    #[test]
    fn logs_has_no_json() {
        let (code, out, err) = lg(&["logs", "--json"], PIPE);
        assert_eq!(code, EXIT_USAGE, "a usage error");
        assert_eq!(out, "", "nothing on standard output");
        assert!(err.contains("logs has no --json"), "{err}");
    }

    #[test]
    fn debug_is_not_in_the_help() {
        let (_, out, _) = lg(&["--help"], PIPE);
        assert!(!out.contains("debug"), "a hidden command: {out}");
        assert!(out.contains("config"), "config is listed");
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
