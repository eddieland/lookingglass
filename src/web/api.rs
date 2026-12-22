//! `/api/v1`: design/http.md, "`/api/v1`". Read-only JSON for pages and agents, behind the same auth as the rest.
//!
//! - `/api/v1/portal.json`, built per request from the state files: the version, the transport, the update state and
//!   each feature's last build. States, times, counts and fixed words only: no path, URL or error text.
//! - `/api/v1/<name>.json`: the `<name>.json` that feature `<name>` publishes in its build (`status`, `tofu`,
//!   `sessions`), unchanged. The old URLs stay.

use serde::Serialize;

use crate::status::{self, Build};
use crate::updater::{Mode, Shown};
use crate::version::BuildInfo;

/// The words a failed build's reason may be; anything else the state file says is `unknown`.
const REASONS: &[&str] = &["timeout", "exit", "no_output", "publish"];

/// What `/api/v1/portal.json` says.
#[derive(Debug, Serialize)]
pub struct Portal {
    /// The document's version.
    pub schema: u32,
    /// What is serving.
    pub version: Version,
    /// `unix` or `tcp`.
    pub transport: &'static str,
    /// Whether the portal updates itself: `off`, `notify` or `apply`.
    pub update: &'static str,
    /// What the update timer last found; absent while it is off.
    pub update_check: Option<Shown>,
    /// Each feature that is on, in name order.
    pub features: Vec<Feature>,
}

/// The binary that serves.
#[derive(Debug, Serialize)]
pub struct Version {
    /// The package version.
    pub package: &'static str,
    /// The build number.
    pub build: u64,
    /// The commit it was built from, if known.
    pub commit: Option<&'static str>,
}

/// One feature's last build.
#[derive(Debug, Serialize)]
pub struct Feature {
    /// The feature.
    pub name: String,
    /// `ok`, `fail`, `unknown` or `not-built`.
    pub state: &'static str,
    /// When the last good build finished.
    pub built_at: Option<String>,
    /// When the last build was tried.
    pub attempted_at: Option<String>,
    /// Why the last build failed: `timeout`, `exit`, `no_output` or `publish`, else `unknown`.
    pub reason: Option<&'static str>,
    /// What the last good build counted.
    pub count: Option<u64>,
    /// What it counted.
    pub count_unit: Option<String>,
}

impl Feature {
    fn from_build(build: Build) -> Self {
        let reason = build.reason.as_deref().map(|reason| {
            REASONS
                .iter()
                .find(|word| **word == reason)
                .copied()
                .unwrap_or("unknown")
        });
        Self {
            name: build.name,
            state: build.state,
            built_at: build.built_at,
            attempted_at: build.attempted_at,
            reason,
            count: build.count,
            count_unit: build.count_unit.filter(|unit| is_word(unit)),
        }
    }
}

/// A unit is the builder's own word (`pages`, `sessions`); anything else is dropped rather than shown.
fn is_word(text: &str) -> bool {
    !text.is_empty() && text.len() <= 32 && text.bytes().all(|b| b.is_ascii_lowercase() || b == b'_' || b == b' ')
}

/// The portal document for this state directory, transport and features.
pub fn portal(
    state: &std::path::Path,
    transport: &'static str,
    update: Mode,
    names: &[String],
    info: &BuildInfo,
) -> Portal {
    Portal {
        schema: 1,
        version: Version {
            package: info.version,
            build: info.build,
            commit: info.commit,
        },
        transport,
        update: update.word(),
        update_check: (update != Mode::Off).then(|| Shown::read(state)),
        features: names
            .iter()
            .map(|name| Feature::from_build(status::build_of(state, name)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_reason_is_a_fixed_word_and_nothing_else() {
        let dir = tempfile::tempdir().expect("a directory");
        fs::create_dir_all(dir.path().join("build")).expect("a directory");
        let write = |name: &str, body: &str| fs::write(dir.path().join(format!("build/{name}.state")), body);
        write("a", "state=fail\nreason=timeout\n").expect("written");
        write(
            "b",
            "state=fail\nreason=/home/x/secret: no such file\ncount_unit=<b>pages</b>\n",
        )
        .expect("written");
        write(
            "c",
            "state=ok\nbuilt_at=2026-12-19T00:00:00Z\ncount=3\ncount_unit=pages\n",
        )
        .expect("written");
        let names = ["a", "b", "c", "d"].map(str::to_owned);
        let portal = portal(dir.path(), "unix", Mode::Off, &names, &BuildInfo::current());
        let json = serde_json::to_value(&portal).expect("JSON");
        assert_eq!(json["schema"], 1, "schema");
        assert_eq!(json["update"], "off", "the timer is off");
        assert!(json["update_check"].is_null(), "so it has found nothing");
        assert_eq!(json["features"][0]["reason"], "timeout", "a known word");
        assert_eq!(json["features"][1]["reason"], "unknown", "error text is never shown");
        assert!(
            json["features"][1]["count_unit"].is_null(),
            "a unit that is not a word is dropped"
        );
        assert_eq!(json["features"][2]["count"], 3, "the count");
        assert_eq!(json["features"][2]["count_unit"], "pages", "its unit");
        assert_eq!(json["features"][3]["state"], "not-built", "no state file");
        assert!(
            !json.to_string().contains("secret"),
            "nothing of the reason's text leaks"
        );
    }
}
