//! `lookingglass.conf`, read as data and never run.
//!
//! The shell core sources the file, so any shell is valid there. This reader takes the subset a config needs and
//! refuses the rest with the line it is on (design/rust.md, "The config and the manifests are shell programs"):
//!
//! - blank lines and lines that start with `#`, after any indent;
//! - `KEY=value`, where the value is empty, one unquoted word, `"double quoted"` or `'single quoted'`, optionally
//!   followed by blanks and a `#` comment;
//! - an unquoted word may start with `~/` (or be `~`), which is the home directory, as the shell has it.
//!
//! Refused: `$` and a backtick anywhere (an expansion or a command), a backslash, `;`, `&`, `|`, `<`, `>`, `(`, `)`,
//! a second word, a value of several quoted parts, `~user`, `export`, and a carriage return. Once read, the values
//! pass the same checks `lg_load_config` makes in `lib/config.sh`, with the same messages.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use serde::Serialize;

/// The keys lookingglass reads and their defaults, in the order of `lookingglass.conf.example`. `~` stands for the
/// home directory.
const KEYS: &[(&str, &str)] = &[
    ("ALLOWED_LOGINS", ""),
    ("VAULT_PATH", "~/vault"),
    ("EXCLUDE", "digests/ .obsidian/ .trash/ templates/"),
    ("LISTEN", "auto"),
    ("AUTO_UPDATE", "off"),
    ("SERVICES", ""),
    ("WATCH_FILE", ""),
    ("SOCKET_PATH", "~/.local/state/lookingglass/caddy.sock"),
    ("PORT", "8484"),
    ("TS_HTTPS_PORT", "443"),
    ("NOTES_INTERVAL", "900"),
    ("STATUS_INTERVAL", "60"),
    ("SITE_TITLE", "lookingglass"),
    ("DISK_WARN_PERCENT", "15"),
    ("DISK_FAIL_PERCENT", "5"),
    ("OPTIONAL_COLLECTORS", ""),
    ("VAULT_SYNC_WARN_HOURS", "24"),
    ("STATUS_FILE", ""),
    ("SESSIONS_USERS", ""),
    ("SESSIONS_NAMES", "off"),
    ("SESSIONS_INTERVAL", "15"),
    ("TOFU_DROP_DIR", ""),
    ("TOFU_INTERVAL", "60"),
];

/// The longest unix socket path: `sun_path` holds 104 bytes on macOS and 108 on Linux, with the closing NUL.
pub const SOCKET_PATH_MAX: usize = 103;

/// Where things are, from the environment the CLI was started with. `main` reads it once, and tests make it up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// `HOME`.
    pub home: Option<PathBuf>,
    /// `LG_ROOT`: the checkout. The current directory when unset.
    pub root: Option<PathBuf>,
    /// `LG_CONF`: the config file. `<root>/lookingglass.conf` when unset.
    pub conf: Option<PathBuf>,
    /// `LG_STATE`: the state directory. `<root>/.run` when unset.
    pub state: Option<PathBuf>,
    /// `LG_FEATURES_DIR`: the features. `<root>/features` when unset.
    pub features: Option<PathBuf>,
    /// The `share/` beside this binary, when it is an applied release: see [`share_beside`].
    pub share: Option<PathBuf>,
    /// The current directory, which a relative `LG_CONF` is read against.
    pub cwd: Option<PathBuf>,
    /// What the service commands read.
    pub service: crate::service::ServiceEnv,
}

impl Places {
    /// The places from this process's environment.
    pub fn from_process() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self {
            home: var("HOME"),
            root: var("LG_ROOT"),
            conf: var("LG_CONF"),
            state: var("LG_STATE"),
            features: var("LG_FEATURES_DIR"),
            share: std::env::current_exe().ok().and_then(|exe| share_beside(&exe)),
            cwd: std::env::current_dir().ok(),
            service: crate::service::ServiceEnv::from_process(),
        }
    }

    /// The checkout.
    pub fn root(&self) -> PathBuf {
        self.root.clone().or_else(|| self.cwd.clone()).unwrap_or_default()
    }

    /// The config file, made absolute against the current directory as the shell core does.
    pub fn conf_path(&self) -> PathBuf {
        match &self.conf {
            Some(conf) if conf.is_absolute() => conf.clone(),
            Some(conf) => self.cwd.clone().unwrap_or_default().join(conf),
            None => self.root().join("lookingglass.conf"),
        }
    }

    /// The state directory.
    pub fn state_path(&self) -> PathBuf {
        self.state.clone().unwrap_or_else(|| self.root().join(".run"))
    }

    /// What the features, the pages and the pins are read from: an applied release's own `share/`, else the checkout.
    pub fn share_path(&self) -> PathBuf {
        self.share.clone().unwrap_or_else(|| self.root())
    }

    /// The directory that holds the features.
    pub fn features_path(&self) -> PathBuf {
        self.features
            .clone()
            .unwrap_or_else(|| self.share_path().join("features"))
    }
}

/// The `share/` an applied release brings, for the binary at `exe`; `None` for any other binary.
///
/// An applied release is `releases/<build>/lookingglass`. The pinned release has a `share/` beside it too and does
/// not use it: it runs in the checkout that pins it, whose features may be newer or, in a test, made up. Whether
/// the directory is there is not asked here, so that a release without one fails and does not use the checkout's.
pub fn share_beside(exe: &Path) -> Option<PathBuf> {
    let home = exe.parent()?;
    let build = home.file_name()?.to_str()?;
    let applied = home.parent()?.file_name()? == "releases" && build.bytes().all(|b| b.is_ascii_digit());
    applied.then(|| home.join("share"))
}

/// Why there is no config at all. A config that is there and wrong is a list of [`Problem`]s instead.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// There is no file.
    #[error("no config at {}: cp lookingglass.conf.example lookingglass.conf and set ALLOWED_LOGINS", .0.display())]
    Missing(PathBuf),
    /// The file is there and cannot be read.
    #[error("cannot read {path}: {error}", path = .0.display(), error = .1)]
    Unreadable(PathBuf, #[source] io::Error),
    /// The file is not UTF-8.
    #[error("{} is not UTF-8 text", .0.display())]
    NotText(PathBuf),
    /// `HOME` is not set, and the defaults and `~` need it.
    #[error("HOME is not set, and the config's paths are under it")]
    NoHome,
    /// The file has a line it refuses or a value that fails a check: the first problem.
    #[error("{0}")]
    Invalid(String),
}

/// How bad a [`Problem`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Read past, and worth knowing: an unknown key, a key set twice.
    Warn,
    /// The shell core or this reader would refuse the file.
    Fail,
}

/// One thing wrong with the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// How bad it is.
    pub level: Level,
    /// The line, counted from 1, when the problem is one line's.
    pub line: Option<usize>,
    /// The key, when there is one.
    pub key: Option<String>,
    /// What is wrong, in one line.
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// A config that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    path: PathBuf,
    state: PathBuf,
    values: BTreeMap<&'static str, String>,
}

impl Config {
    /// The file it was read from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The state directory (`LG_STATE`).
    pub fn state(&self) -> &Path {
        &self.state
    }

    /// A key's value, after the defaults and the checks; `None` for a key lookingglass does not read.
    /// `ALLOWED_LOGINS` is normalised to `a,b`, as the shell core exports it.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// The allowed logins.
    pub fn allowed_logins(&self) -> impl Iterator<Item = &str> {
        self.get("ALLOWED_LOGINS").unwrap_or_default().split(',')
    }

    /// Every key and its value, in the order of the example file.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &str)> {
        KEYS.iter().map(|(key, _)| (*key, self.get(key).unwrap_or_default()))
    }
}

/// What reading the file found: the config, when nothing failed, and every problem.
#[derive(Debug, Clone)]
pub struct Checked {
    /// The file.
    pub path: PathBuf,
    /// The config, when no problem is a [`Level::Fail`].
    pub config: Option<Config>,
    /// Every problem, in the order of the file, then the checks of the values.
    pub problems: Vec<Problem>,
    /// How many lines the file has.
    pub lines: usize,
    /// How many keys it sets.
    pub keys: usize,
}

/// Reads and checks the config the places name, reporting every problem.
///
/// # Errors
///
/// When there is no file to read, or `HOME` is unknown: see [`ConfigError`].
pub fn check(places: &Places) -> Result<Checked, ConfigError> {
    let path = places.conf_path();
    let home = places.home.clone().ok_or(ConfigError::NoHome)?;
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(ConfigError::Missing(path)),
        Err(error) => return Err(ConfigError::Unreadable(path, error)),
    };
    let text = String::from_utf8(bytes).map_err(|_| ConfigError::NotText(path.clone()))?;
    Ok(check_text(&text, &path, &places.state_path(), &home))
}

/// Reads and checks the config the places name.
///
/// # Errors
///
/// When there is no file, or it has a problem that fails: the first such problem, as the shell core would stop.
pub fn load(places: &Places) -> Result<Config, ConfigError> {
    let checked = check(places)?;
    if let Some(config) = checked.config {
        return Ok(config);
    }
    let first = checked.problems.iter().find(|p| p.level == Level::Fail);
    Err(ConfigError::Invalid(first.map_or_default(ToString::to_string)))
}

/// [`check`] on text already read. `path` is only named in messages; `state` is `LG_STATE`.
pub fn check_text(text: &str, path: &Path, state: &Path, home: &Path) -> Checked {
    let home_text = home.to_string_lossy().into_owned();
    let mut problems = Vec::new();
    let mut set: BTreeMap<&'static str, (usize, String)> = BTreeMap::new();
    let mut refused_keys: Vec<String> = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        let number = index + 1;
        match parse_line(line, &home_text) {
            Ok(None) => {}
            Ok(Some((key, value))) => match KEYS.iter().find(|(k, _)| *k == key) {
                Some((known, _)) => {
                    if let Some((before, _)) = set.get(known) {
                        problems.push(Problem {
                            level: Level::Warn,
                            line: Some(number),
                            key: Some(key.clone()),
                            message: format!("{key} is set again, after line {before}; this value counts"),
                        });
                    }
                    set.insert(known, (number, value));
                }
                None => problems.push(Problem {
                    level: Level::Warn,
                    line: Some(number),
                    key: Some(key.clone()),
                    message: format!("{key} is not a key lookingglass reads"),
                }),
            },
            Err(refused) => {
                if let Some(key) = &refused.key {
                    refused_keys.push(key.clone());
                }
                problems.push(Problem {
                    level: Level::Fail,
                    line: Some(number),
                    key: refused.key,
                    message: refused.message,
                });
            }
        }
    }
    let lines = text.lines().count();

    let mut values: BTreeMap<&'static str, String> = KEYS
        .iter()
        .map(|(key, default)| (*key, expand_home(default, &home_text)))
        .collect();
    let keys = set.len();
    for (key, (_, value)) in set {
        values.insert(key, value);
    }
    let conf = path.display().to_string();
    let state_text = state.to_string_lossy().into_owned();
    for problem in validate(&mut values, &conf, &state_text) {
        // A key whose line was refused already has its problem; its default would only add a misleading one.
        if problem.key.as_ref().is_some_and(|key| refused_keys.contains(key)) {
            continue;
        }
        problems.push(problem);
    }

    let config = (!problems.iter().any(|p| p.level == Level::Fail)).then(|| Config {
        path: path.to_path_buf(),
        state: state.to_path_buf(),
        values,
    });
    Checked {
        path: path.to_path_buf(),
        config,
        problems,
        lines,
        keys,
    }
}

/// `~` and a leading `~/` as the home directory.
fn expand_home(value: &str, home: &str) -> String {
    if value == "~" {
        home.to_owned()
    } else if let Some(rest) = value.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        value.to_owned()
    }
}

/// A line this reader refuses: what is wrong, and the key when it got that far.
#[derive(Debug, PartialEq, Eq)]
struct Refused {
    key: Option<String>,
    message: String,
}

/// The characters an unquoted word may not hold: each would make the shell do something other than assign text.
const UNQUOTED_REFUSED: &[char] = &['$', '`', '\\', '"', '\'', ';', '&', '|', '<', '>', '(', ')'];

/// One line: `None` for a blank line or a comment, the key and its value for an assignment.
fn parse_line(line: &str, home: &str) -> Result<Option<(String, String)>, Refused> {
    let refuse = |key: Option<&str>, message: String| Refused {
        key: key.map(str::to_owned),
        message,
    };
    if line.contains('\r') {
        return Err(refuse(
            None,
            "has a carriage return: save the file with plain newlines".to_owned(),
        ));
    }
    let line = line.trim_start_matches([' ', '\t']);
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let Some((key, rest)) = line.split_once('=') else {
        return Err(refuse(None, "is not KEY=value, a comment or a blank line".to_owned()));
    };
    if !is_key(key) {
        let shown: String = key.chars().take(40).collect();
        return Err(refuse(
            None,
            format!("'{shown}' is not a key: KEY=value, with nothing before the key"),
        ));
    }
    let (value, after) = parse_value(rest, home).map_err(|message| refuse(Some(key), format!("{key}: {message}")))?;
    let after_blank = after.trim_start_matches([' ', '\t']);
    // A comment needs a blank before its `#`: `a#b` is one word, as in the shell.
    let comment = after_blank.starts_with('#') && after_blank.len() < after.len();
    if !(after_blank.is_empty() || comment) {
        return Err(refuse(
            Some(key),
            format!("{key}: the value is more than one word: put it in quotes, as one quoted part"),
        ));
    }
    Ok(Some((key.to_owned(), value)))
}

/// A shell variable name.
fn is_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The value at the start of `rest`, and what follows it.
fn parse_value<'a>(rest: &'a str, home: &str) -> Result<(String, &'a str), String> {
    if let Some(quoted) = rest.strip_prefix('"') {
        let Some((inside, after)) = quoted.split_once('"') else {
            return Err("the double quote is not closed on this line".to_owned());
        };
        if let Some(c) = inside.chars().find(|c| ['$', '`', '\\'].contains(c)) {
            return Err(format!(
                "'{c}' is refused inside double quotes: this file is read as data, and nothing in it is expanded"
            ));
        }
        return Ok((inside.to_owned(), after));
    }
    if let Some(quoted) = rest.strip_prefix('\'') {
        let Some((inside, after)) = quoted.split_once('\'') else {
            return Err("the single quote is not closed on this line".to_owned());
        };
        return Ok((inside.to_owned(), after));
    }
    let end = rest.find([' ', '\t']).unwrap_or(rest.len());
    let (word, after) = rest.split_at(end);
    if let Some(c) = word.chars().find(|c| UNQUOTED_REFUSED.contains(c)) {
        let why = match c {
            '$' | '`' => "this file is read as data, so nothing in it is expanded or run (write the value out)",
            '"' | '\'' => "a value is one word or one quoted part, not both",
            _ => "it means something to the shell: put the value in single quotes",
        };
        return Err(format!("'{c}' is refused: {why}"));
    }
    if word.starts_with('~') && word != "~" && !word.starts_with("~/") {
        return Err("only a leading ~/ is read as the home directory, not ~user: write the path out".to_owned());
    }
    Ok((expand_home(word, home), after))
}

/// The checks `lg_load_config` makes, with its messages, on every value at once. Normalises `ALLOWED_LOGINS`.
fn validate(values: &mut BTreeMap<&'static str, String>, conf: &str, state: &str) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut fail = |key: &str, message: String| {
        problems.push(Problem {
            level: Level::Fail,
            line: None,
            key: Some(key.to_owned()),
            message,
        });
    };
    let get = |values: &BTreeMap<&'static str, String>, key: &str| values.get(key).cloned().unwrap_or_default();

    match logins(&get(values, "ALLOWED_LOGINS"), conf) {
        Ok(joined) => {
            values.insert("ALLOWED_LOGINS", joined);
        }
        Err(message) => fail("ALLOWED_LOGINS", message),
    }

    let listen = get(values, "LISTEN");
    if !matches!(listen.as_str(), "auto" | "unix" | "tcp") {
        fail(
            "LISTEN",
            format!("LISTEN must be auto, unix or tcp in {conf} (got '{listen}')"),
        );
    }
    let update = get(values, "AUTO_UPDATE");
    if !matches!(update.as_str(), "off" | "notify" | "apply") {
        fail(
            "AUTO_UPDATE",
            format!("AUTO_UPDATE must be off, notify or apply in {conf} (got '{update}')"),
        );
    }
    for key in [
        "PORT",
        "TS_HTTPS_PORT",
        "NOTES_INTERVAL",
        "STATUS_INTERVAL",
        "DISK_WARN_PERCENT",
        "DISK_FAIL_PERCENT",
        "VAULT_SYNC_WARN_HOURS",
    ] {
        let value = get(values, key);
        if !is_positive_whole(&value) {
            fail(
                key,
                format!("{key} must be a positive whole number in {conf} (got '{value}')"),
            );
        } else if matches!(key, "PORT" | "TS_HTTPS_PORT") && value.parse::<u32>().map_or(true, |port| port > 65535) {
            fail(key, format!("{key} must be at most 65535 in {conf} (got '{value}')"));
        }
    }

    let paths = [
        ("VAULT_PATH", get(values, "VAULT_PATH")),
        ("SOCKET_PATH", get(values, "SOCKET_PATH")),
        ("STATUS_FILE", get(values, "STATUS_FILE")),
        ("LG_STATE", state.to_owned()),
    ];
    for (key, value) in &paths {
        if *key == "STATUS_FILE" && value.is_empty() {
            continue;
        }
        if value.chars().any(|c| matches!(c, '"' | '`' | '{' | '}' | '\\' | '\n')) {
            fail(
                key,
                format!("{key} in {conf} contains a quote, backtick, brace, backslash or newline"),
            );
        } else if !value.starts_with('/') {
            fail(key, format!("{key} must be an absolute path in {conf} (got '{value}')"));
        }
    }
    let socket = get(values, "SOCKET_PATH");
    if socket.contains('|') {
        fail("SOCKET_PATH", format!("SOCKET_PATH in {conf} must not contain '|'"));
    }
    if socket.len() > SOCKET_PATH_MAX {
        fail(
            "SOCKET_PATH",
            format!("SOCKET_PATH in {conf} is longer than {SOCKET_PATH_MAX} bytes, the limit for a unix socket"),
        );
    }
    problems
}

/// `ALLOWED_LOGINS` as `a,b`: blanks around a login and empty entries dropped, every login checked. The messages are
/// `lg_load_config`'s.
fn logins(value: &str, conf: &str) -> Result<String, String> {
    if value.is_empty() {
        return Err(format!(
            "ALLOWED_LOGINS is not set in {conf} (your Tailscale login, as the admin console shows it)"
        ));
    }
    let mut kept = Vec::new();
    for login in value.split(',') {
        let login: String = login
            .chars()
            .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'))
            .collect();
        if login.is_empty() {
            continue;
        }
        if login
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '+' | '-')))
        {
            return Err(format!(
                "ALLOWED_LOGINS in {conf}: '{login}' has a character outside A-Z a-z 0-9 @ . _ + -"
            ));
        }
        kept.push(login);
    }
    if kept.is_empty() {
        return Err(format!("ALLOWED_LOGINS in {conf} has no login in it"));
    }
    Ok(kept.join(","))
}

/// A whole number above 0 written without a leading zero, as `lib/config.sh` takes one.
fn is_positive_whole(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('0') && value.bytes().all(|b| b.is_ascii_digit())
}

/// What `lookingglass config check --json` prints.
#[derive(Debug, Serialize)]
pub struct Report<'a> {
    /// The document's version.
    pub schema: u32,
    /// The file.
    pub path: String,
    /// Whether the config passed.
    pub ok: bool,
    /// How many lines the file has.
    pub lines: usize,
    /// How many keys it sets.
    pub keys: usize,
    /// Every problem.
    pub problems: &'a [Problem],
}

impl Checked {
    /// The JSON report.
    pub fn report(&self) -> Report<'_> {
        Report {
            schema: 1,
            path: self.path.display().to_string(),
            ok: self.config.is_some(),
            lines: self.lines,
            keys: self.keys,
            problems: &self.problems,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/home/portal";

    fn checked(text: &str) -> Checked {
        check_text(
            text,
            Path::new("/c/lookingglass.conf"),
            Path::new("/c/.run"),
            Path::new(HOME),
        )
    }

    fn fails(text: &str) -> Vec<String> {
        checked(text)
            .problems
            .into_iter()
            .filter(|p| p.level == Level::Fail)
            .map(|p| p.to_string())
            .collect()
    }

    fn value(text: &str, key: &str) -> String {
        let checked = checked(text);
        let config = checked
            .config
            .unwrap_or_else(|| panic!("{text:?} passes: {:?}", checked.problems));
        config.get(key).expect("a known key").to_owned()
    }

    const LOGIN: &str = "ALLOWED_LOGINS=a@example.com\n";

    #[test]
    fn the_example_file_passes_once_a_login_is_set() {
        let example = include_str!("../lookingglass.conf.example").replace("ALLOWED_LOGINS=\n", LOGIN);
        let checked = checked(&example);
        assert_eq!(checked.problems, Vec::new(), "the example has no problem");
        let config = checked.config.expect("the example passes");
        assert_eq!(
            config.get("VAULT_PATH"),
            Some("/home/portal/vault"),
            "~/ is the home directory"
        );
        assert_eq!(
            config.get("EXCLUDE"),
            Some("digests/ .obsidian/ .trash/ templates/"),
            "a double-quoted value"
        );
        assert_eq!(config.get("SESSIONS_NAMES"), Some("off"), "names stay off");
    }

    #[test]
    fn defaults_fill_what_the_file_leaves_out() {
        let checked = checked(LOGIN);
        assert_eq!(checked.keys, 1, "one key set");
        let config = checked.config.expect("a login is enough");
        for (key, want) in [
            ("PORT", "8484"),
            ("SOCKET_PATH", "/home/portal/.local/state/lookingglass/caddy.sock"),
            ("TOFU_DROP_DIR", ""),
            ("TOFU_INTERVAL", "60"),
            ("SESSIONS_INTERVAL", "15"),
        ] {
            assert_eq!(config.get(key), Some(want), "{key}'s default");
        }
        assert_eq!(config.get("NOT_A_KEY"), None, "an unknown key has no value");
    }

    #[test]
    fn the_value_forms_a_config_uses() {
        for (line, want) in [
            ("SITE_TITLE=plain", "plain"),
            ("SITE_TITLE=", ""),
            ("SITE_TITLE=\"two words\"", "two words"),
            ("SITE_TITLE='$HOME and `id`'", "$HOME and `id`"),
            ("SITE_TITLE=x # a comment", "x"),
            ("SITE_TITLE=\"x\"\t# a comment", "x"),
            ("  SITE_TITLE=indented", "indented"),
            ("SITE_TITLE=a#b", "a#b"),
            ("SITE_TITLE=~", HOME),
            ("SITE_TITLE=a~b", "a~b"),
        ] {
            assert_eq!(value(&format!("{LOGIN}{line}\n"), "SITE_TITLE"), want, "{line:?}");
        }
    }

    #[test]
    fn hostile_lines_are_refused_with_their_line() {
        for (line, words) in [
            ("VAULT_PATH=$HOME/vault", "'$' is refused"),
            ("VAULT_PATH=${HOME}/vault", "'$' is refused"),
            ("SITE_TITLE=$(id)", "'$' is refused"),
            ("SITE_TITLE=`id`", "'`' is refused"),
            ("SITE_TITLE=\"$(id)\"", "inside double quotes"),
            ("SITE_TITLE=\"a\\\"b\"", "inside double quotes"),
            ("SITE_TITLE=a;id", "';' is refused"),
            ("SITE_TITLE=a&&id", "'&' is refused"),
            ("SITE_TITLE=a|id", "'|' is refused"),
            ("SITE_TITLE=a>/tmp/x", "'>' is refused"),
            ("SITE_TITLE=two words", "more than one word"),
            ("SITE_TITLE=\"a\"b", "more than one word"),
            ("SITE_TITLE=a\"b\"", "one word or one quoted part"),
            ("SITE_TITLE=\"open", "not closed"),
            ("SITE_TITLE='open", "not closed"),
            ("VAULT_PATH=~root/vault", "not ~user"),
            ("export SITE_TITLE=x", "is not a key"),
            ("SITE_TITLE =x", "is not a key"),
            ("1KEY=x", "is not a key"),
            ("rm -rf /", "is not KEY=value"),
            ("SITE_TITLE=x\r", "carriage return"),
        ] {
            let text = format!("{LOGIN}# a comment\n\n{line}\n");
            let fails = fails(&text);
            assert_eq!(fails.len(), 1, "{line:?} is one problem: {fails:?}");
            assert!(fails[0].starts_with("line 4: "), "{line:?} names its line: {fails:?}");
            assert!(fails[0].contains(words), "{line:?} says {words:?}: {fails:?}");
            assert!(checked(&text).config.is_none(), "{line:?} leaves no config");
        }
    }

    #[test]
    fn a_refused_line_does_not_also_report_its_default() {
        let fails = fails("ALLOWED_LOGINS=$(whoami)\n");
        assert_eq!(
            fails.len(),
            1,
            "only the line, not 'ALLOWED_LOGINS is not set': {fails:?}"
        );
    }

    #[test]
    fn logins_are_trimmed_joined_and_checked() {
        assert_eq!(
            value(
                "ALLOWED_LOGINS=' a@example.com , ,b.c+d@sub-domain.example.org'\n",
                "ALLOWED_LOGINS"
            ),
            "a@example.com,b.c+d@sub-domain.example.org",
            "blanks and empty entries are dropped"
        );
        for (line, words) in [
            ("ALLOWED_LOGINS=", "ALLOWED_LOGINS is not set in /c/lookingglass.conf"),
            ("ALLOWED_LOGINS=' , '", "has no login in it"),
            ("ALLOWED_LOGINS=*", "'*' has a character outside"),
            ("ALLOWED_LOGINS='a@example.com,*'", "'*' has a character outside"),
            ("ALLOWED_LOGINS='a b@example.com'", ""),
        ] {
            let fails = fails(&format!("{line}\n"));
            if words.is_empty() {
                // Blanks inside a login are dropped, as the shell's `tr -d` does: `ab@example.com`.
                assert_eq!(fails, Vec::<String>::new(), "{line:?} passes");
                continue;
            }
            assert_eq!(fails.len(), 1, "{line:?}: {fails:?}");
            assert!(fails[0].contains(words), "{line:?} says {words:?}: {fails:?}");
        }
    }

    #[test]
    fn numbers_ports_and_listen_are_checked() {
        for (line, words) in [
            (
                "PORT=0",
                "PORT must be a positive whole number in /c/lookingglass.conf (got '0')",
            ),
            ("PORT=08484", "positive whole number"),
            ("PORT=-1", "positive whole number"),
            ("PORT=65536", "PORT must be at most 65535"),
            ("PORT=99999999999999999999999", "at most 65535"),
            ("TS_HTTPS_PORT=abc", "TS_HTTPS_PORT must be a positive whole number"),
            ("STATUS_INTERVAL=", "STATUS_INTERVAL must be a positive whole number"),
            ("DISK_FAIL_PERCENT=5.5", "positive whole number"),
            (
                "AUTO_UPDATE=yes",
                "AUTO_UPDATE must be off, notify or apply in /c/lookingglass.conf (got 'yes')",
            ),
            (
                "LISTEN=udp",
                "LISTEN must be auto, unix or tcp in /c/lookingglass.conf (got 'udp')",
            ),
        ] {
            let fails = fails(&format!("{LOGIN}{line}\n"));
            assert_eq!(fails.len(), 1, "{line:?}: {fails:?}");
            assert!(fails[0].contains(words), "{line:?} says {words:?}: {fails:?}");
        }
        assert_eq!(
            value(&format!("{LOGIN}PORT=65535\n"), "PORT"),
            "65535",
            "the highest port"
        );
    }

    #[test]
    fn paths_and_the_socket_limit() {
        for (line, words) in [
            ("VAULT_PATH=vault", "VAULT_PATH must be an absolute path"),
            (
                "VAULT_PATH='/a{b}'",
                "contains a quote, backtick, brace, backslash or newline",
            ),
            ("STATUS_FILE=relative.md", "STATUS_FILE must be an absolute path"),
            ("SOCKET_PATH='/tmp/a|b.sock'", "must not contain '|'"),
        ] {
            let fails = fails(&format!("{LOGIN}{line}\n"));
            assert_eq!(fails.len(), 1, "{line:?}: {fails:?}");
            assert!(fails[0].contains(words), "{line:?} says {words:?}: {fails:?}");
        }
        // 103 bytes is the limit, counted in bytes, not characters.
        let at_limit = format!("/{}", "s".repeat(SOCKET_PATH_MAX - 1));
        assert_eq!(
            value(&format!("{LOGIN}SOCKET_PATH={at_limit}\n"), "SOCKET_PATH"),
            at_limit,
            "103 bytes"
        );
        let over = format!("/{}", "s".repeat(SOCKET_PATH_MAX));
        let fails = fails(&format!("{LOGIN}SOCKET_PATH={over}\n"));
        assert!(fails[0].contains("longer than 103 bytes"), "104 bytes: {fails:?}");
        let wide = format!("/{}é", "s".repeat(SOCKET_PATH_MAX - 2));
        assert_eq!(wide.chars().count(), SOCKET_PATH_MAX, "103 characters");
        assert!(
            fails_of(&format!("{LOGIN}SOCKET_PATH={wide}\n")).contains("longer than 103 bytes"),
            "but 104 bytes"
        );
        let state = check_text(LOGIN, Path::new("/c"), Path::new("run"), Path::new(HOME));
        assert!(
            state.problems[0].message.contains("LG_STATE must be an absolute path"),
            "LG_STATE is checked too"
        );
    }

    fn fails_of(text: &str) -> String {
        fails(text).join("\n")
    }

    #[test]
    fn unknown_and_repeated_keys_are_warnings() {
        let checked = checked(&format!("{LOGIN}NOT_A_KEY=1\nPORT=1\nPORT=2\n"));
        let warns: Vec<String> = checked.problems.iter().map(ToString::to_string).collect();
        assert_eq!(
            warns,
            [
                "line 2: NOT_A_KEY is not a key lookingglass reads",
                "line 4: PORT is set again, after line 3; this value counts",
            ],
            "two warnings"
        );
        assert_eq!(
            checked.config.expect("warnings pass").get("PORT"),
            Some("2"),
            "the last value counts"
        );
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let fails = fails("SITE_TITLE=$x\nPORT=0\nLISTEN=udp\n");
        assert_eq!(
            fails.len(),
            4,
            "the line, the missing login, PORT and LISTEN: {fails:?}"
        );
    }

    #[test]
    fn places_resolve_as_the_shell_core_does() {
        let places = Places {
            root: Some(PathBuf::from("/repo")),
            conf: Some(PathBuf::from("my.conf")),
            cwd: Some(PathBuf::from("/work")),
            ..Places::default()
        };
        assert_eq!(
            places.conf_path(),
            PathBuf::from("/work/my.conf"),
            "a relative LG_CONF is against the cwd"
        );
        assert_eq!(places.state_path(), PathBuf::from("/repo/.run"), "the state directory");
        assert_eq!(places.features_path(), PathBuf::from("/repo/features"), "the features");
        let applied = Places {
            share: share_beside(Path::new("/repo/releases/61/lookingglass")),
            ..Places::default()
        };
        assert_eq!(
            applied.features_path(),
            PathBuf::from("/repo/releases/61/share/features"),
            "an applied release's features"
        );
        for other in [
            "/repo/.cache/release/lookingglass-61-x/lookingglass",
            "/repo/releases/x/lookingglass",
        ] {
            assert_eq!(share_beside(Path::new(other)), None, "{other}");
        }
        let bare = Places {
            cwd: Some(PathBuf::from("/work")),
            ..Places::default()
        };
        assert_eq!(
            bare.conf_path(),
            PathBuf::from("/work/lookingglass.conf"),
            "the root is the cwd"
        );
    }
}
