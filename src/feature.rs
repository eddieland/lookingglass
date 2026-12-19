//! The features: each `features/<name>/feature.toml`, resolved against the config.
//!
//! `features/notes/feature.toml` describes the format. Until the shell core goes, each directory also has the
//! shell `manifest`, and the two must resolve to the same values (`tests/features.rs`, `tests/core.sh`). The
//! checks are `_lg_manifest_load` and `lg_features_check` from `lib/features.sh`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// What `feature.toml` holds, before the config is applied.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    route: String,
    build: String,
    interval: Interval,
    title: String,
    summary: String,
    enabled_if: Option<String>,
    fingerprint: Option<String>,
    slash: Option<Slash>,
    root_files: Option<Vec<String>>,
    timeout: Option<u64>,
    csp: Option<Vec<String>>,
}

/// A fixed interval, or one that follows a config key.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Interval {
    Seconds(u64),
    Key(IntervalKey),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct IntervalKey {
    key: String,
    default: u64,
    min: Option<u64>,
}

/// How a feature's route treats a missing trailing slash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Slash {
    /// `/route` redirects to `/route/`.
    #[default]
    Redirect,
    /// `/route` and `/route/` are served alike.
    Both,
}

impl Slash {
    /// The word the manifest uses.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Redirect => "redirect",
            Self::Both => "both",
        }
    }
}

/// A feature, resolved against the config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Feature {
    /// The directory name.
    pub name: String,
    /// `/` and one segment.
    pub route: String,
    /// The build command, run from the feature's directory as `<build> <outdir>`.
    pub build: String,
    /// Seconds between scheduler checks.
    pub interval: u64,
    /// The bar link and the card title.
    pub title: String,
    /// The card's one line.
    pub summary: String,
    /// The page's Content-Security-Policy, or empty for the portal's.
    pub csp: String,
    /// The trailing-slash rule.
    pub slash: Slash,
    /// Files of the build also served at the root.
    pub root_files: Vec<String>,
    /// The command that prints a token for the build's inputs, if any.
    pub fingerprint: Option<String>,
    /// Seconds a build may run.
    pub timeout: u64,
    /// Whether this box has set the feature up.
    pub enabled: bool,
}

impl Feature {
    /// The values as the shell manifest has them, `KEY=value` in the manifest's order: what the parity checks
    /// compare.
    pub fn manifest_lines(&self) -> Vec<String> {
        [
            ("NAME", self.name.clone()),
            ("ROUTE", self.route.clone()),
            ("BUILD", self.build.clone()),
            ("INTERVAL", self.interval.to_string()),
            ("TITLE", self.title.clone()),
            ("SUMMARY", self.summary.clone()),
            ("CSP", self.csp.clone()),
            ("SLASH", self.slash.word().to_owned()),
            ("ROOT_FILES", self.root_files.join(" ")),
            ("FINGERPRINT", self.fingerprint.clone().unwrap_or_default()),
            ("TIMEOUT", self.timeout.to_string()),
            ("ENABLED", if self.enabled { "yes" } else { "no" }.to_owned()),
        ]
        .into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect()
    }
}

/// A feature that cannot be used, and why: the portal does not start with one (SPEC.md).
#[derive(Debug, thiserror::Error)]
pub enum FeatureError {
    /// The features directory cannot be listed.
    #[error("cannot list {path}: {error}", path = .0.display(), error = .1)]
    List(PathBuf, #[source] std::io::Error),
    /// A `feature.toml` is wrong.
    #[error("{path}: {message}", path = .0.display(), message = .1)]
    Invalid(PathBuf, String),
    /// Two features, or a feature and the portal, claim one path.
    #[error("feature '{0}' claims {1}, which another feature or the portal already serves")]
    Claimed(String, String),
}

/// Every feature under `dir`, in name order, resolved against `config`; with `all`, also those this box has not
/// set up. A directory with neither `feature.toml` nor `manifest` is not a feature.
///
/// # Errors
///
/// The first feature that is wrong, or the first path claimed twice among the features that are on.
pub fn discover(dir: &Path, config: &Config, all: bool) -> Result<Vec<Feature>, FeatureError> {
    let entries = fs::read_dir(dir).map_err(|error| FeatureError::List(dir.to_path_buf(), error))?;
    let mut names: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok().map(|name| (name, entry.path())))
        .collect();
    names.sort();

    let mut features = Vec::new();
    for (name, path) in names {
        let toml = path.join("feature.toml");
        if !toml.is_file() {
            if path.join("manifest").is_file() {
                return Err(FeatureError::Invalid(
                    toml,
                    "is missing: the manifest beside it needs a feature.toml".to_owned(),
                ));
            }
            continue;
        }
        let feature = load(&toml, &name, config)?;
        if feature.enabled || all {
            features.push(feature);
        }
    }

    let mut seen: BTreeSet<String> = BTreeSet::from(["/assets".to_owned()]);
    for feature in features.iter().filter(|f| f.enabled) {
        let claims = std::iter::once(feature.route.clone()).chain(feature.root_files.iter().map(|f| format!("/{f}")));
        for claim in claims {
            if !seen.insert(claim.clone()) {
                return Err(FeatureError::Claimed(feature.name.clone(), claim));
            }
        }
    }
    Ok(features)
}

/// One `feature.toml`, for the feature in directory `name`.
///
/// # Errors
///
/// When the file cannot be read, is not the format, or fails a check.
pub fn load(path: &Path, name: &str, config: &Config) -> Result<Feature, FeatureError> {
    let invalid = |message: String| FeatureError::Invalid(path.to_path_buf(), message);
    let text = fs::read_to_string(path).map_err(|error| invalid(format!("cannot be read: {error}")))?;
    let file: File = toml::from_str(&text).map_err(|error| invalid(error.message().to_owned()))?;
    resolve(file, name, config).map_err(invalid)
}

/// The config key `key` names, which must be one lookingglass reads.
fn config_value<'a>(config: &'a Config, key: &str, field: &str) -> Result<&'a str, String> {
    config
        .get(key)
        .ok_or_else(|| format!("{field} names {key}, which is not a key of lookingglass.conf"))
}

fn resolve(file: File, dir: &str, config: &Config) -> Result<Feature, String> {
    if dir.is_empty()
        || !dir.starts_with(|c: char| c.is_ascii_lowercase())
        || !dir
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(format!(
            "'{dir}' is not a feature name (lower-case letters, digits and '-', starting with a letter)"
        ));
    }
    for (field, value) in [
        ("name", &file.name),
        ("route", &file.route),
        ("build", &file.build),
        ("title", &file.title),
        ("summary", &file.summary),
    ] {
        if value.is_empty() {
            return Err(format!("{field} is required"));
        }
    }
    if file.name != dir {
        return Err(format!(
            "name must equal the directory name '{dir}' (got '{}')",
            file.name
        ));
    }
    let segment = file.route.strip_prefix('/').unwrap_or_default();
    if segment.is_empty()
        || !segment
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || segment == "assets"
    {
        return Err(format!(
            "route must be / and one segment of a-z 0-9 -, and /assets belongs to the portal (got '{}')",
            file.route
        ));
    }

    let interval = match &file.interval {
        Interval::Seconds(seconds) => *seconds,
        Interval::Key(rule) => {
            let raw = config_value(config, &rule.key, "interval")?;
            let mut seconds = if !raw.is_empty() && !raw.starts_with('0') && raw.bytes().all(|b| b.is_ascii_digit()) {
                raw.parse().unwrap_or(rule.default)
            } else {
                rule.default
            };
            if let Some(min) = rule.min {
                seconds = seconds.max(min);
            }
            seconds
        }
    };
    let timeout = file.timeout.unwrap_or(900);
    for (field, value) in [("interval", interval), ("timeout", timeout)] {
        if value == 0 {
            return Err(format!("{field} must be a positive whole number of seconds"));
        }
    }

    let csp = file.csp.unwrap_or_default().join("; ");
    if csp.chars().any(|c| matches!(c, '"' | '`' | '{' | '}' | '\\' | '\n')) {
        return Err("csp contains a quote, backtick, brace, backslash or newline".to_owned());
    }
    let root_files = file.root_files.unwrap_or_default();
    for root_file in &root_files {
        if root_file.is_empty()
            || root_file.starts_with('.')
            || !root_file
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(format!("root_files entry '{root_file}' is not a plain file name"));
        }
    }
    let enabled = match &file.enabled_if {
        Some(key) => !config_value(config, key, "enabled_if")?.is_empty(),
        None => true,
    };
    Ok(Feature {
        name: file.name,
        route: file.route,
        build: file.build,
        interval,
        title: file.title,
        summary: file.summary,
        csp,
        slash: file.slash.unwrap_or_default(),
        root_files,
        fingerprint: file.fingerprint,
        timeout,
        enabled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::check_text;

    fn config(extra: &str) -> Config {
        check_text(
            &format!("ALLOWED_LOGINS=a@example.com\n{extra}"),
            Path::new("/c/lookingglass.conf"),
            Path::new("/c/.run"),
            Path::new("/home/portal"),
        )
        .config
        .expect("the config passes")
    }

    fn resolved(toml: &str, extra: &str) -> Result<Feature, String> {
        let file: File = toml::from_str(toml).map_err(|e| e.message().to_owned())?;
        resolve(file, "demo", &config(extra))
    }

    const BASE: &str =
        "name = \"demo\"\nroute = \"/demo\"\nbuild = \"./build.sh\"\ntitle = \"Demo\"\nsummary = \"s\"\n";

    #[test]
    fn an_interval_follows_its_key_with_a_default_and_a_minimum() {
        let toml = format!("{BASE}interval = {{ key = \"TOFU_INTERVAL\", default = 60, min = 10 }}\n");
        for (line, want) in [
            ("", 60),
            ("TOFU_INTERVAL=300\n", 300),
            ("TOFU_INTERVAL=3\n", 10),
            ("TOFU_INTERVAL=abc\n", 60),
            ("TOFU_INTERVAL=05\n", 60),
            ("TOFU_INTERVAL=\n", 60),
            ("TOFU_INTERVAL=99999999999999999999999\n", 60),
        ] {
            let feature = resolved(&toml, line).expect("the feature resolves");
            assert_eq!(feature.interval, want, "{line:?}");
        }
    }

    #[test]
    fn enabled_if_follows_its_key() {
        let toml = format!("{BASE}interval = 5\nenabled_if = \"TOFU_DROP_DIR\"\n");
        assert!(!resolved(&toml, "").expect("resolves").enabled, "off while empty");
        assert!(
            resolved(&toml, "TOFU_DROP_DIR=/x\n").expect("resolves").enabled,
            "on once set"
        );
    }

    #[test]
    fn defaults_for_what_is_left_out() {
        let feature = resolved(&format!("{BASE}interval = 5\n"), "").expect("resolves");
        assert_eq!(
            feature.manifest_lines(),
            [
                "NAME=demo",
                "ROUTE=/demo",
                "BUILD=./build.sh",
                "INTERVAL=5",
                "TITLE=Demo",
                "SUMMARY=s",
                "CSP=",
                "SLASH=redirect",
                "ROOT_FILES=",
                "FINGERPRINT=",
                "TIMEOUT=900",
                "ENABLED=yes",
            ],
            "the manifest's defaults"
        );
    }

    #[test]
    fn wrong_files_are_refused() {
        for (toml, words) in [
            (format!("{BASE}interval = 5\nsurprise = 1\n"), "unknown field"),
            (
                format!("{BASE}interval = 0\n"),
                "interval must be a positive whole number",
            ),
            (
                format!("{BASE}interval = 5\ntimeout = 0\n"),
                "timeout must be a positive whole number",
            ),
            (
                format!("{BASE}interval = {{ key = \"NOPE\", default = 5 }}\n"),
                "NOPE, which is not a key",
            ),
            (
                format!("{BASE}interval = {{ key = \"PORT\", default = 5, max = 9 }}\n"),
                "did not match",
            ),
            (
                format!("{BASE}interval = 5\nenabled_if = \"NOPE\"\n"),
                "NOPE, which is not a key",
            ),
            (
                format!("{BASE}interval = 5\nslash = \"sometimes\"\n"),
                "unknown variant",
            ),
            (
                format!("{BASE}interval = 5\nroot_files = [\"../x\"]\n"),
                "is not a plain file name",
            ),
            (
                format!("{BASE}interval = 5\nroot_files = [\".hidden\"]\n"),
                "is not a plain file name",
            ),
            (
                format!("{BASE}interval = 5\ncsp = [\"default-src {{x}}\"]\n"),
                "csp contains",
            ),
            (
                BASE.replace("/demo", "/assets") + "interval = 5\n",
                "/assets belongs to the portal",
            ),
            (
                BASE.replace("/demo", "/a/b") + "interval = 5\n",
                "route must be / and one segment",
            ),
            (
                BASE.replace("/demo", "demo") + "interval = 5\n",
                "route must be / and one segment",
            ),
            (
                BASE.replace("\"demo\"", "\"other\"") + "interval = 5\n",
                "name must equal the directory name",
            ),
            (BASE.replace("\"Demo\"", "\"\"") + "interval = 5\n", "title is required"),
            (BASE.to_owned(), "missing field `interval`"),
        ] {
            let error = resolved(&toml, "").expect_err("refused");
            assert!(error.contains(words), "{toml:?} says {words:?}: {error}");
        }
    }
}
