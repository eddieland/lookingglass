//! Building a feature: a port of `lg_feature_build` and `lg_cmd_build` (lib/features.sh), PR 12 of design/rust.md.
//!
//! One build of feature `<name>`, holding `<state>/build/<name>.lock`:
//!
//! 1. its `fingerprint` command, if any, gives a token; an unchanged token after a good build skips the build;
//! 2. its `build` command runs from the feature's directory as `<build> <outdir>`, in a process group of its own,
//!    with the config in its environment, output to `<state>/build/<name>.log`, for at most `timeout` seconds;
//! 3. a run that exits 0 and leaves an `index.html` is published: moved under `www/<name>/versions/`, then
//!    `current` is pointed at it with one rename, and all but the newest two versions are removed;
//! 4. `<state>/build/<name>.state` records the result, replaced with one rename.
//!
//! A failed build leaves the last good one live. Every file and its format is the shell's, so the shell's
//! scheduler and this builder can take turns on the same state directory.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::clock;
use crate::config::Config;
use crate::feature::Feature;
use crate::process;

/// How long a `fingerprint` command may run.
const FINGERPRINT_TIMEOUT: Duration = Duration::from_secs(120);
/// How many published versions are kept.
const KEEP: usize = 2;
/// Exit status of a run cut short by its time limit, as `timeout(1)` and `lg_timeout` report it.
const TIMED_OUT: i32 = 124;

/// What one build came to: the shell's `LG_BUILD_RESULT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Built and published.
    Built,
    /// The fingerprint was unchanged after a good build: nothing ran.
    Skipped,
    /// The build failed; the last good one stays live.
    Failed,
    /// Another build of the feature holds its lock.
    Busy,
    /// No such feature, or its `feature.toml` is wrong.
    Invalid,
}

impl Outcome {
    /// The shell's word for it.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Built => "built",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::Busy => "busy",
            Self::Invalid => "invalid",
        }
    }

    /// What `lg_feature_build` returns: 0 for built or skipped, 2 for busy, 1 otherwise.
    pub const fn code(self) -> u8 {
        match self {
            Self::Built | Self::Skipped => 0,
            Self::Busy => 2,
            Self::Failed | Self::Invalid => 1,
        }
    }
}

/// What a stop signal must undo: the running command's process group, and the lock this process holds.
#[derive(Debug, Default)]
struct Held {
    group: Option<u32>,
    lock: Option<(PathBuf, PathBuf, PathBuf)>,
}

static HELD: Mutex<Held> = Mutex::new(Held {
    group: None,
    lock: None,
});

fn held() -> std::sync::MutexGuard<'static, Held> {
    HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Logs as `lg_log` does: with a timestamp and the pid under the supervisor (`LG_LOG_TS`), plain otherwise.
pub fn log(message: &str) {
    let _ignored = io::stderr().lock().write_all(line(message).as_bytes());
}

/// Set by `serve`, whose log is the service's: every line from then on has a timestamp and the pid.
static TIMESTAMPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Puts the timestamp and pid on every later line of [`log`], as `LG_LOG_TS=1` does.
pub fn timestamp_logs() {
    TIMESTAMPS.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn line(message: &str) -> String {
    if TIMESTAMPS.load(std::sync::atomic::Ordering::Relaxed)
        || std::env::var_os("LG_LOG_TS").is_some_and(|v| !v.is_empty())
    {
        format!(
            "{} lookingglass[{}]: {message}\n",
            clock::iso(SystemTime::now()),
            std::process::id()
        )
    } else {
        format!("lookingglass: {message}\n")
    }
}

/// Builds features for one config.
#[derive(Debug)]
pub struct Builder {
    state: PathBuf,
    features_dir: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl Builder {
    /// A builder whose commands see `env` on top of this process's environment: the config's keys, the pins and
    /// the paths, as `lg_load_config` and `lg_tools_ensure` export them for the shell's builds.
    pub fn new(config: &Config, features_dir: &Path, env: Vec<(OsString, OsString)>) -> Self {
        Self {
            state: config.state().to_path_buf(),
            features_dir: features_dir.to_path_buf(),
            env,
        }
    }

    /// One build of `feature`. Without `force`, an unchanged fingerprint after a good build skips it.
    pub fn build(&self, feature: &Feature, force: bool) -> Outcome {
        let name = feature.name.as_str();
        let dir = self.features_dir.join(name);
        let www = self.state.join("www").join(name);
        let build_dir = self.state.join("build");
        let base = |ext: &str| build_dir.join(format!("{name}.{ext}"));
        if fs::create_dir_all(&www).is_err() || fs::create_dir_all(&build_dir).is_err() {
            return Outcome::Invalid;
        }
        // Tightens a directory made before the umask was set.
        let _ignored = fs::set_permissions(&self.state, fs::Permissions::from_mode(0o700));
        let meta = base("meta");
        let mut env = self.env.clone();
        env.push(("LG_FEATURE_NAME".into(), name.into()));
        env.push(("LG_FEATURE_META".into(), meta.clone().into()));

        // The token is taken before the build: an input that changes while it runs gives a new token next time.
        let token = feature.fingerprint.as_deref().map_or_else(String::new, |command| {
            let token = fingerprint(&dir, command, &env);
            if token.is_empty() {
                log(&format!(
                    "{name}: the FINGERPRINT command gave no token, so the build runs"
                ));
            }
            token
        });
        if !force
            && !token.is_empty()
            && fs::read_to_string(base("fingerprint")).is_ok_and(|t| t.trim_end_matches('\n') == token)
            && state_value(&base("state"), "state") == "ok"
            && www.join("current/index.html").is_file()
        {
            return Outcome::Skipped;
        }

        let lock = base("lock");
        if !take_lock(&lock, name, feature.timeout + 300) {
            log(&format!("{name}: another build of this feature is running"));
            return Outcome::Busy;
        }
        held().lock = Some((lock.clone(), www.clone(), meta.clone()));

        let started = Instant::now();
        let attempted_at = clock::iso(SystemTime::now());
        // Holding the lock, so any tmp dir here was left by a build that was killed.
        remove_tmp(&www);
        let out = www.join(format!(
            "tmp.{}-{}",
            clock::stamp(SystemTime::now()),
            std::process::id()
        ));
        let _ignored = fs::write(&meta, "");
        let status = run_build(&dir, &feature.build, &out, &env, &base("log"), feature.timeout);

        let mut reason = match status {
            Some(TIMED_OUT) => Some("timeout"),
            Some(0) if out.join("index.html").is_file() => None,
            Some(0) => Some("no_output"),
            _ => Some("exit"),
        };
        let (mut count, mut unit) = (String::new(), String::new());
        if reason.is_none() {
            (count, unit) = counted(&meta);
            if publish(&www, &out).is_err() {
                reason = Some("publish");
            }
        }

        let run = Run {
            name,
            state: base("state"),
            log: base("log"),
            attempted_at,
            started,
        };
        let outcome = reason.map_or_else(
            || run.built(&count, &unit, &token, &base("fingerprint")),
            |reason| {
                let _ignored = fs::remove_dir_all(&out);
                run.failed(reason, status.unwrap_or(1))
            },
        );
        let _ignored = fs::remove_file(&meta);
        let _ignored = fs::remove_dir_all(&lock);
        held().lock = None;
        outcome
    }
}

/// One build's record, once its command has run.
struct Run<'a> {
    name: &'a str,
    state: PathBuf,
    log: PathBuf,
    attempted_at: String,
    started: Instant,
}

impl Run<'_> {
    /// Records a failure. `built_at` and the count keep describing the last good build, which is still live.
    fn failed(&self, reason: &str, status: i32) -> Outcome {
        let keep = |key| state_value(&self.state, key);
        let (built_at, count, unit) = (keep("built_at"), keep("count"), keep("count_unit"));
        write_state(
            &self.state,
            &["fail", &self.attempted_at, &built_at, &count, &unit, reason],
        );
        log(&format!(
            "{}: build failed ({reason}, status {status}) after {}s; the last good build stays live; log: {}",
            self.name,
            self.started.elapsed().as_secs(),
            self.log.display()
        ));
        Outcome::Failed
    }

    /// Records a good build, and the fingerprint it was built from.
    fn built(&self, count: &str, unit: &str, token: &str, fingerprint: &Path) -> Outcome {
        let built_at = clock::iso(SystemTime::now());
        write_state(&self.state, &["ok", &self.attempted_at, &built_at, count, unit, ""]);
        if token.is_empty() {
            let _ignored = fs::remove_file(fingerprint);
        } else {
            replace(fingerprint, &format!("{token}\n"));
        }
        let counted = if count.is_empty() {
            String::new()
        } else {
            format!(" ({count} {})", if unit.is_empty() { "items" } else { unit })
        };
        log(&format!(
            "{}: built in {}s{counted}",
            self.name,
            self.started.elapsed().as_secs()
        ));
        Outcome::Built
    }
}

/// The token a `fingerprint` command prints, without any blank; empty when it fails, times out or prints none.
fn fingerprint(dir: &Path, command: &str, env: &[(OsString, OsString)]) -> String {
    let Some(mut command) = command_in(dir, command, env) else {
        return String::new();
    };
    command.stdout(Stdio::piped()).stderr(Stdio::inherit());
    let Ok(mut child) = spawn(&mut command) else {
        return String::new();
    };
    let mut stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut text = String::new();
        if let Some(stdout) = stdout.as_mut() {
            let _ignored = stdout.read_to_string(&mut text);
        }
        text
    });
    let status = finish(&mut child, FINGERPRINT_TIMEOUT);
    let text = reader.join().unwrap_or_default();
    if status == Some(0) {
        text.chars()
            .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
            .collect()
    } else {
        String::new()
    }
}

/// Runs `<build> <out>` with its output in `log`. The exit status, 124 when the time ran out, `None` when it
/// could not start or was killed by a signal.
fn run_build(dir: &Path, build: &str, out: &Path, env: &[(OsString, OsString)], log: &Path, secs: u64) -> Option<i32> {
    let mut command = command_in(dir, build, env)?;
    command.arg(out);
    let file = fs::File::create(log).ok()?;
    command.stdout(file.try_clone().ok()?).stderr(file);
    let mut child = spawn(&mut command).ok()?;
    finish(&mut child, Duration::from_secs(secs))
}

/// A command line split into words the way the shell splits the manifest's (no globbing), run from `dir`.
fn command_in(dir: &Path, line: &str, env: &[(OsString, OsString)]) -> Option<Command> {
    let mut words = line.split([' ', '\t', '\n']).filter(|w| !w.is_empty());
    let program = words.next()?;
    // A relative program with a slash is relative to the feature's directory, as after the shell's `cd`.
    let program = if program.contains('/') {
        dir.join(program)
    } else {
        PathBuf::from(program)
    };
    let mut command = Command::new(program);
    command
        .args(words)
        .current_dir(dir)
        .stdin(Stdio::null())
        .envs(env.iter().cloned());
    Some(command)
}

/// Starts a command in a process group of its own, recorded so a stop signal can end the whole group.
fn spawn(command: &mut Command) -> io::Result<Child> {
    command.process_group(0);
    let child = command.spawn()?;
    held().group = Some(child.id());
    Ok(child)
}

/// Waits for `child` for at most `limit`; then TERM to its group, two seconds, and KILL, as `lg_timeout` does.
fn finish(child: &mut Child, limit: Duration) -> Option<i32> {
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            Ok(None) => break None,
            Err(_) => return None,
        }
    };
    let group = child.id();
    let result = status.map_or_else(
        || {
            stop_group(group);
            let _ignored = child.wait();
            Some(TIMED_OUT)
        },
        |status| status.code().or_else(|| status.signal().map(|_| 1)),
    );
    // Whatever the command left running in its group goes with it.
    signal_group("KILL", group);
    held().group = None;
    result
}

fn signal_group(signal: &str, group: u32) {
    let _ignored = Command::new("kill")
        .args(["-s", signal, "--", &format!("-{group}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// TERM to a process group, up to two seconds for it to go, then KILL.
fn stop_group(group: u32) {
    signal_group("TERM", group);
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(100));
        let alive = Command::new("kill")
            .args(["-s", "0", "--", &format!("-{group}")])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !alive {
            return;
        }
    }
    signal_group("KILL", group);
}

/// Takes the lock directory, holding this process's pid. A lock is stale when its holder is gone or it is older
/// than `max_age` seconds, which no build can be: then it is moved aside in one rename and taken.
fn take_lock(lock: &Path, name: &str, max_age: u64) -> bool {
    for _ in 0..3 {
        if fs::create_dir(lock).is_ok() {
            let _ignored = fs::write(lock.join("pid"), format!("{}\n", std::process::id()));
            return true;
        }
        let read_pid = || {
            fs::read_to_string(lock.join("pid"))
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let mut pid = read_pid();
        if pid.is_empty() {
            // The holder may be between its mkdir and writing its pid.
            thread::sleep(Duration::from_secs(1));
            pid = read_pid();
        }
        let Ok(made) = fs::metadata(lock).and_then(|m| m.modified()) else {
            continue;
        };
        let age = SystemTime::now().duration_since(made).map_or(0, |d| d.as_secs());
        if alive(&pid) && age <= max_age {
            return false;
        }
        let aside = lock.with_extension(format!("lock.stale.{}", std::process::id()));
        let _ignored = fs::remove_dir_all(&aside);
        if fs::rename(lock, &aside).is_err() {
            continue;
        }
        // Make sure it is the lock that was judged stale, not a fresh one another builder took in between.
        let now = fs::read_to_string(aside.join("pid"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        if now != pid {
            if fs::rename(&aside, lock).is_err() {
                let _ignored = fs::remove_dir_all(&aside);
            }
            return false;
        }
        let _ignored = fs::remove_dir_all(&aside);
        log(&format!("{name}: removed a stale build lock"));
    }
    false
}

fn alive(pid: &str) -> bool {
    !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && process::run("kill", &["-s", "0", pid]).is_some_and(|ran| ran.success)
}

pub(crate) fn remove_tmp(www: &Path) {
    for entry in fs::read_dir(www).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with("tmp.") {
            let _ignored = fs::remove_dir_all(entry.path());
        }
    }
}

/// The count and its unit a good build wrote to its meta file: the last valid line of each.
fn counted(meta: &Path) -> (String, String) {
    let text = fs::read_to_string(meta).unwrap_or_default();
    let last = |key: &str, ok: fn(&str) -> bool| {
        text.lines()
            .filter_map(|line| line.strip_prefix(key))
            .rfind(|value| ok(value))
            .unwrap_or_default()
            .to_owned()
    };
    (
        last("count=", |v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())),
        last("count_unit=", |v| {
            (1..=12).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_lowercase())
        }),
    )
}

/// The first value of `key` in a state file; empty when there is none.
fn state_value(file: &Path, key: &str) -> String {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
        .unwrap_or_default()
        .to_owned()
}

/// Writes a state file's six keys in their order, in one rename.
fn write_state(file: &Path, values: &[&str; 6]) {
    let keys = ["state", "attempted_at", "built_at", "count", "count_unit", "reason"];
    let text = keys.iter().zip(values).fold(String::new(), |mut text, (k, v)| {
        text.push_str(k);
        text.push('=');
        text.push_str(v);
        text.push('\n');
        text
    });
    replace(file, &text);
}

fn replace(file: &Path, text: &str) {
    let tmp = PathBuf::from(format!("{}.tmp.{}", file.display(), std::process::id()));
    if fs::write(&tmp, text).is_ok() && fs::rename(&tmp, file).is_err() {
        let _ignored = fs::remove_file(&tmp);
    }
}

/// Moves `out` under `www/versions/`, points `www/current` at it with one rename, and prunes.
fn publish(www: &Path, out: &Path) -> io::Result<()> {
    let versions = www.join("versions");
    fs::create_dir_all(&versions)?;
    // Ids sort by time, and are never reused: a second publish within one second waits for the next.
    let id = loop {
        let id = format!("{}-{}", clock::stamp(SystemTime::now()), std::process::id());
        if !versions.join(&id).exists() {
            break id;
        }
        thread::sleep(Duration::from_millis(200));
    };
    fs::rename(out, versions.join(&id))?;
    let link = www.join(format!("current.tmp.{}", std::process::id()));
    let _ignored = fs::remove_file(&link);
    symlink(format!("versions/{id}"), &link)?;
    if let Err(error) = fs::rename(&link, www.join("current")) {
        let _ignored = fs::remove_file(&link);
        return Err(error);
    }
    prune(www);
    Ok(())
}

/// Removes all but the newest [`KEEP`] versions, never the current one, and only names a publish made.
fn prune(www: &Path) {
    let current = fs::read_link(www.join("current"))
        .ok()
        .and_then(|target| target.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let mut names: Vec<String> = fs::read_dir(www.join("versions"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    for name in names.iter().skip(KEEP) {
        let ours = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'T' || b == b'Z' || b == b'-');
        if *name != current && ours {
            let _ignored = fs::remove_dir_all(www.join("versions").join(name));
        }
    }
}

/// On INT, TERM or HUP: end the running command's group, remove only a lock this process took (with its tmp
/// dirs and meta file), and exit 130, as `_lg_build_abort` does.
pub fn abort_on_signals() {
    thread::spawn(|| {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            return;
        };
        runtime.block_on(async {
            use tokio::signal::unix::{SignalKind, signal};
            let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
                signal(SignalKind::terminate()),
                signal(SignalKind::interrupt()),
                signal(SignalKind::hangup()),
            ) else {
                return std::future::pending().await;
            };
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
                _ = hup.recv() => {}
            }
        });
        // Held until the exit: the build's own thread blocks at its next look, so it cannot record the killed
        // command as a failure, or return, first.
        let held = held();
        abort(&held);
    });
}

#[expect(
    clippy::exit,
    reason = "a stop signal ends the build from its own thread, as the shell's trap does"
)]
fn abort(held: &Held) -> ! {
    if let Some(group) = held.group {
        stop_group(group);
    }
    if let Some((lock, www, meta)) = &held.lock {
        remove_tmp(www);
        let _ignored = fs::remove_file(meta);
        let _ignored = fs::remove_dir_all(lock);
    }
    // Not through `log`: the build's thread holds the standard streams' locks for the whole run.
    if let Ok(mut stderr) = fs::OpenOptions::new().write(true).open("/dev/fd/2") {
        let _ignored = stderr.write_all(line("build interrupted").as_bytes());
    }
    std::process::exit(130)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_are_the_shells() {
        let all = [
            (Outcome::Built, "built", 0),
            (Outcome::Skipped, "skipped", 0),
            (Outcome::Failed, "failed", 1),
            (Outcome::Busy, "busy", 2),
            (Outcome::Invalid, "invalid", 1),
        ];
        for (outcome, word, code) in all {
            assert_eq!((outcome.word(), outcome.code()), (word, code), "{word}");
        }
    }

    #[test]
    fn the_count_is_the_last_valid_line() {
        let dir = tempfile::tempdir().expect("a directory");
        let meta = dir.path().join("m");
        fs::write(&meta, "count=3\ncount=x\ncount_unit=pages\ncount_unit=Too-Long-Unit\n").expect("written");
        assert_eq!(
            counted(&meta),
            ("3".to_owned(), "pages".to_owned()),
            "invalid lines are skipped"
        );
        fs::write(&meta, "count=3\ncount=4\ncount_unit=abcdefghijklm\n").expect("written");
        assert_eq!(
            counted(&meta),
            ("4".to_owned(), String::new()),
            "a unit over 12 letters is dropped"
        );
    }

    #[test]
    fn publish_swaps_current_and_keeps_two() {
        let dir = tempfile::tempdir().expect("a directory");
        let www = dir.path().join("www");
        for n in 0..4 {
            let out = dir.path().join(format!("out{n}"));
            fs::create_dir_all(&out).expect("a directory");
            fs::write(out.join("index.html"), format!("{n}")).expect("written");
            publish(&www, &out).expect("published");
        }
        assert_eq!(
            fs::read_to_string(www.join("current/index.html")).expect("read"),
            "3",
            "the newest is current"
        );
        let target = fs::read_link(www.join("current")).expect("a link");
        assert!(target.starts_with("versions"), "a relative link: {}", target.display());
        assert_eq!(
            fs::read_dir(www.join("versions")).expect("listed").count(),
            KEEP,
            "two versions kept"
        );
    }

    #[test]
    fn words_split_like_the_shell() {
        let dir = Path::new("/features/alpha");
        let command = command_in(dir, "./fp.sh  token\tx", &[]).expect("a command");
        assert_eq!(
            command.get_program(),
            "/features/alpha/./fp.sh",
            "relative to the feature"
        );
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["token", "x"], "split on blanks, no globbing");
        assert!(command_in(dir, "  ", &[]).is_none(), "an empty command");
    }
}
