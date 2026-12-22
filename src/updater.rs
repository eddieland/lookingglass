//! The update timer that `serve` runs (design/rust.md, "The timer").
//!
//! `AUTO_UPDATE` is `off` (the default: no request is ever made), `notify` (look, and say so on `/status`) or
//! `apply` (also install it, and hand over). Every five minutes a thread asks what [`Source::latest`] asks. The timer
//! and SIGHUP are the only triggers: no request to the portal reaches this.
//!
//! What it found is in `<state>/update.state`, fixed words, times and build numbers only: `/status` and
//! `/api/v1/portal.json` show it.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minisign_verify::PublicKey;
use serde::Serialize;

use crate::build::log;
use crate::config::Config;
use crate::releases::Releases;
use crate::update::{self, Error, Release, Source};

/// How often the timer looks. The first look is this long after the start, so a service that keeps restarting does not
/// keep asking.
const EVERY: Duration = Duration::from_secs(300);

/// What the timer does with a newer release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Nothing: it never looks.
    Off,
    /// It says that there is one.
    Notify,
    /// It installs it and hands over.
    Apply,
}

impl Mode {
    /// `AUTO_UPDATE`. The config's own check has refused anything but the three words.
    pub fn of(config: &Config) -> Self {
        match config.get("AUTO_UPDATE") {
            Some("notify") => Self::Notify,
            Some("apply") => Self::Apply,
            _ => Self::Off,
        }
    }

    /// The word in the config.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Notify => "notify",
            Self::Apply => "apply",
        }
    }
}

/// What one look found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Nothing newer than what runs.
    Current(u64),
    /// A newer release, which the mode leaves alone.
    Available(u64),
    /// A newer release that was tried or rejected before.
    Held(u64),
    /// A newer release, checked and unpacked, with its binary.
    Staged(u64, PathBuf),
    /// No release passed the checks, or it could not be installed. The text is for the log alone.
    Failed(String),
}

impl Found {
    /// The word `/status` shows.
    const fn word(&self) -> &'static str {
        match self {
            Self::Current(_) => "current",
            Self::Available(_) => "available",
            Self::Held(_) => "held",
            Self::Staged(..) => "applying",
            Self::Failed(_) => "failed",
        }
    }

    /// The latest release's build, if one passed the checks.
    const fn build(&self) -> Option<u64> {
        match self {
            Self::Current(build) | Self::Available(build) | Self::Held(build) | Self::Staged(build, _) => Some(*build),
            Self::Failed(_) => None,
        }
    }
}

/// The words `state` may be in `update.state`; anything else is `unknown`.
const STATES: &[&str] = &["current", "available", "held", "applying", "failed"];

/// Looks once. `running` is the build that serves; a development build (0) never replaces itself.
pub fn look(
    source: &Source,
    keys: &[PublicKey],
    running: u64,
    mode: Mode,
    releases: &Releases,
    node: impl FnOnce(&Path) -> Result<(), String>,
) -> Found {
    let release: Release = match source.latest(keys, update::TARGET) {
        Ok(release) => release,
        Err(error) => return Found::Failed(error.to_string()),
    };
    let build = release.build;
    if build <= running {
        return Found::Current(build);
    }
    if releases.mark_of(build).is_some() {
        return Found::Held(build);
    }
    if mode != Mode::Apply || running == 0 {
        return Found::Available(build);
    }
    let staged = source
        .stage(&release, releases.dir())
        .map_err(|error: Error| error.to_string())
        .and_then(|binary| node(&binary).map(|()| binary));
    match staged {
        Ok(binary) => Found::Staged(build, binary),
        Err(error) => Found::Failed(error),
    }
}

/// The timer: at most one look at a time, on a thread of its own, so that serving never waits for one.
#[derive(Debug)]
pub struct Timer {
    mode: Mode,
    every: Duration,
    releases: Releases,
    cache: PathBuf,
    said: Option<Found>,
}

impl Timer {
    /// A timer for `config`, installing into `releases` and with Node in `cache`. `LG_UPDATE_EVERY` is the interval in
    /// seconds, for the tests.
    pub fn new(config: &Config, releases: Releases, cache: PathBuf) -> Self {
        let every = std::env::var("LG_UPDATE_EVERY")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
            .map_or(EVERY, Duration::from_secs);
        Self {
            mode: Mode::of(config),
            every,
            releases,
            cache,
            said: None,
        }
    }

    /// The mode.
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Waits for the interval, looks once and returns what it found; never returns when the mode is off. Dropping it
    /// gives up on the look: its thread ends by itself, and what it was unpacking is swept later.
    pub async fn next(&self) -> Found {
        if self.mode == Mode::Off {
            return std::future::pending().await;
        }
        tokio::time::sleep(self.every).await;
        let (tell, told) = tokio::sync::oneshot::channel();
        let (mode, releases, cache) = (self.mode, self.releases.clone(), self.cache.clone());
        // Not `spawn_blocking`: the runtime would wait for that thread when the service stops.
        std::thread::spawn(move || {
            let running = crate::version::BuildInfo::current().build;
            let found = match (Source::from_env(), update::keys()) {
                (Ok(source), Ok(keys)) => look(&source, &keys, running, mode, &releases, |binary| {
                    update::fetch_node(&binary.with_file_name("share"), &cache)
                }),
                (Err(error), _) | (_, Err(error)) => Found::Failed(error.to_string()),
            };
            let _ignored = tell.send(found);
        });
        told.await
            .unwrap_or_else(|_| Found::Failed("the update check ended early".to_owned()))
    }

    /// Records what a look found, and logs it when it differs from the last one.
    pub fn record(&mut self, state: &Path, found: &Found) {
        let mut record = Record::read(state);
        found.word().clone_into(&mut record.state);
        record.checked_at = Some(crate::clock::iso(std::time::SystemTime::now()));
        if let Some(build) = found.build() {
            record.latest = Some(build);
        }
        record.write(state);
        if self.said.as_ref() == Some(found) {
            return;
        }
        match found {
            Found::Current(build) => log(&format!(
                "update: build {build} is the latest, and nothing newer than this"
            )),
            Found::Available(build) => log(&format!(
                "update: build {build} is available: `update apply` installs it"
            )),
            Found::Held(build) => log(&format!(
                "update: build {build} was tried or rejected before; not applying it"
            )),
            Found::Staged(build, _) => log(&format!("update: build {build} is signed, checked and unpacked")),
            Found::Failed(why) => log(&format!("update: no release to apply: {why}")),
        }
        self.said = Some(found.clone());
    }
}

/// `update.state`: `key=value` lines, as the builds' state files are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// One of the words [`Shown::state`] has, or empty before the first look.
    pub state: String,
    /// When the last look was.
    pub checked_at: Option<String>,
    /// The latest release then.
    pub latest: Option<u64>,
    /// When a release was last applied, by the timer or by hand.
    pub applied_at: Option<String>,
}

impl Record {
    /// Reads the file; empty when there is none.
    pub fn read(state: &Path) -> Self {
        let text = fs::read_to_string(state.join("update.state")).unwrap_or_default();
        let get = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Self {
            state: get("state").unwrap_or_default(),
            checked_at: get("checked_at").filter(|at| is_time(at)),
            latest: get("latest").and_then(|build| build.parse().ok()),
            applied_at: get("applied_at").filter(|at| is_time(at)),
        }
    }

    /// Notes that an applied release has taken over.
    pub fn applied(state: &Path) {
        let mut record = Self::read(state);
        "current".clone_into(&mut record.state);
        record.applied_at = Some(crate::clock::iso(std::time::SystemTime::now()));
        record.write(state);
    }

    fn write(&self, state: &Path) {
        let mut text = format!("state={}\n", self.state);
        let latest = self.latest.map(|build| build.to_string());
        for (key, value) in [
            ("checked_at", &self.checked_at),
            ("latest", &latest),
            ("applied_at", &self.applied_at),
        ] {
            let _ignored = writeln!(text, "{key}={}", value.as_deref().unwrap_or_default());
        }
        crate::serve::replace(&state.join("update.state"), &text);
    }
}

/// What `/api/v1/portal.json` says about updates.
#[derive(Debug, Serialize)]
pub struct Shown {
    /// `current`, `available`, `held`, `applying`, `failed`, or `unknown` before the first look.
    pub state: &'static str,
    /// When the last look was.
    pub checked_at: Option<String>,
    /// The latest release then.
    pub latest: Option<u64>,
    /// When a release was last applied.
    pub applied_at: Option<String>,
}

impl Shown {
    /// The record in `state`, in fixed words.
    pub fn read(state: &Path) -> Self {
        let record = Record::read(state);
        Self {
            state: STATES
                .iter()
                .find(|word| **word == record.state)
                .copied()
                .unwrap_or("unknown"),
            checked_at: record.checked_at,
            latest: record.latest,
            applied_at: record.applied_at,
        }
    }
}

/// Whether `text` has the shape `2026-12-21T23:54:50Z`.
fn is_time(text: &str) -> bool {
    text.len() == 20
        && text.bytes().zip(b"dddd-dd-ddTdd:dd:ddZ").all(|(byte, shape)| {
            if *shape == b'd' {
                byte.is_ascii_digit()
            } else {
                byte == *shape
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_is_kept_across_looks_and_shows_only_words_times_and_numbers() {
        let dir = tempfile::tempdir().expect("a directory");
        assert_eq!(Shown::read(dir.path()).state, "unknown", "before the first look");
        Record::applied(dir.path());
        let mut timer = Timer {
            mode: Mode::Notify,
            every: EVERY,
            releases: Releases::new(dir.path().join("releases")),
            cache: PathBuf::new(),
            said: None,
        };
        timer.record(dir.path(), &Found::Available(70));
        let shown = Shown::read(dir.path());
        assert_eq!((shown.state, shown.latest), ("available", Some(70)));
        assert!(shown.checked_at.is_some() && shown.applied_at.is_some());
        timer.record(dir.path(), &Found::Failed("cannot reach https://secret".to_owned()));
        let shown = Shown::read(dir.path());
        assert_eq!(
            (shown.state, shown.latest),
            ("failed", Some(70)),
            "the last known build"
        );
        let text = fs::read_to_string(dir.path().join("update.state")).expect("the file");
        assert!(!text.contains("secret"), "the reason is for the log alone: {text}");
        fs::write(
            dir.path().join("update.state"),
            "state=<b>\nchecked_at=/home/x\nlatest=x\napplied_at=2026-12-21T23:54:50Z\n",
        )
        .expect("written");
        let shown = Shown::read(dir.path());
        assert_eq!((shown.state, shown.checked_at, shown.latest), ("unknown", None, None));
        assert_eq!(shown.applied_at.as_deref(), Some("2026-12-21T23:54:50Z"));
    }
}
