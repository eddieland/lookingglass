//! The updater: finds the latest release, checks its signature and unpacks it.
//!
//! `lookingglass update check` and `update apply` are built on it (design/rust.md, "Distribution and trust").
//!
//! The latest release is found the way a person would: `releases/latest` redirects to `releases/tag/build-N`. Then
//! `SHA256SUMS` and `SHA256SUMS.minisig` are fetched for that build, and the signature must verify against a key
//! compiled in from `src/release-keys.pub`, with a trusted comment naming that same build. A release that fails
//! any of this is not an update, and up to here nothing is written.
//!
//! [`Source::stage`] then downloads the tarball into a private directory beside the releases, and unpacks it only
//! once it has the signed SHA-256. The unpacked binary must report that build and commit before the directory is
//! renamed to `<releases>/<build>`, so a directory of that name is always a complete, checked release.
//!
//! The downloads run `/usr/bin/curl`, over HTTPS only including redirects, with time and size limits, so this
//! crate carries no TLS stack. No token is ever sent. `LG_UPDATE_URL` replaces the releases URL for the tests'
//! loopback server and accepts nothing but `http://127.0.0.1:<port>`: a signature is still required, so it can only
//! make the updater find no update.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

/// The `schema` of the document `update check --json` prints. Raise it when a field changes meaning.
pub const SCHEMA: u32 = 1;

/// Where releases are published: the URL `scripts/release-verify.sh` uses too.
const RELEASES: &str = "https://github.com/eddieland/lookingglass/releases";

/// The variable that points the updater at the tests' loopback server instead.
pub const URL_VAR: &str = "LG_UPDATE_URL";

/// The public keys a release may be signed with, one to a line; `#` starts a comment line.
const KEYS: &str = include_str!("release-keys.pub");

/// The target this binary was built for, which names its release tarball. Empty if the build did not know it.
pub const TARGET: &str = env!("LG_BUILD_TARGET");

/// The `curl` that downloads: the system's, by its full path, so no `PATH` entry can stand in for it.
const CURL: &str = "/usr/bin/curl";

/// The largest `SHA256SUMS` or signature accepted, in bytes. Both are a few hundred.
const SMALL_FILE: usize = 64 * 1024;

/// The longest one request may take, in seconds.
const MAX_TIME: &str = "60";

/// The largest tarball accepted, in bytes. A release is a few megabytes.
const TARBALL: u64 = 100 * 1024 * 1024;

/// The most a tarball may unpack to, in bytes.
const UNPACKED: u64 = 500 * 1024 * 1024;

/// The longest the tarball's download may take, in seconds.
const TARBALL_TIME: &str = "300";

/// The longest a release's binary may take to report its version.
const VERSION_TIME: Duration = Duration::from_secs(30);

/// The file in `share/` that says which build it came with: the line that build's `version` prints.
pub const SHARE_STAMP: &str = "VERSION";

/// Why a release is not an update.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// `src/release-keys.pub` holds no usable key.
    #[error("no release key is compiled in: src/release-keys.pub {0}")]
    Keys(String),
    /// `LG_UPDATE_URL` is set to something other than a loopback address.
    #[error("{URL_VAR} may only be http://127.0.0.1:<port>, for tests")]
    Url,
    /// `curl` could not be run, or did not succeed.
    #[error("cannot download {what}: {why}")]
    Download {
        /// What was being downloaded.
        what: String,
        /// Why it failed.
        why: String,
    },
    /// `releases/latest` did not redirect to a build's tag.
    #[error("the releases page did not name the latest build")]
    NoLatest,
    /// The signature file cannot be read as one.
    #[error("SHA256SUMS.minisig is not a minisign signature")]
    BadSignatureFile,
    /// No committed key verifies the signature.
    #[error("SHA256SUMS is not signed by a committed key")]
    Unsigned,
    /// The trusted comment does not name the build the release is tagged with.
    #[error("the signature is for {found}, and the release is build {build}")]
    WrongBuild {
        /// The tag's build.
        build: u64,
        /// What the trusted comment says, cut to fit.
        found: String,
    },
    /// `SHA256SUMS` does not list the tarball exactly once with a SHA-256.
    #[error("SHA256SUMS does not list {0} once with a SHA-256")]
    NotListed(String),
    /// The tarball is not the bytes that were signed.
    #[error("{0} does not have the SHA-256 that was signed")]
    BadChecksum(String),
    /// The tarball cannot be read, or holds something other than files and directories under its own name.
    #[error("{tarball} is refused: {why}")]
    BadTarball {
        /// The tarball.
        tarball: String,
        /// What is wrong with it.
        why: String,
    },
    /// The unpacked binary does not run, or reports another build or commit.
    #[error("the binary in {0} does not report the build and commit that were signed")]
    BadBinary(String),
    /// The release brings no `share/`, or another build's.
    #[error("{0} holds no share/ from its own build")]
    BadShare(String),
    /// The release could not be written.
    #[error("cannot write under {dir}: {why}")]
    Write {
        /// The releases directory.
        dir: String,
        /// Why.
        why: String,
    },
}

/// A release whose `SHA256SUMS` a committed key has signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Release {
    /// Its build number.
    pub build: u64,
    /// The full commit it was built from, as the trusted comment names it.
    pub commit: String,
    /// The name of the tarball for this machine's target.
    pub tarball: String,
    /// That tarball's SHA-256, in lowercase hex, as the signed `SHA256SUMS` lists it.
    pub sha256: String,
}

/// The keys compiled in.
///
/// # Errors
///
/// If the file holds no key, more than two, or a line that is not a minisign public key.
pub fn keys() -> Result<Vec<PublicKey>, Error> {
    parse_keys(KEYS)
}

/// The keys in a file laid out as `src/release-keys.pub`.
fn parse_keys(text: &str) -> Result<Vec<PublicKey>, Error> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    if lines.is_empty() {
        return Err(Error::Keys("holds no key".into()));
    }
    if lines.len() > 2 {
        return Err(Error::Keys("holds more than two keys".into()));
    }
    lines
        .iter()
        .map(|line| PublicKey::from_base64(line).map_err(|_| Error::Keys("holds a line that is not a key".into())))
        .collect()
}

/// The name of the tarball of `build` for `target`, as `scripts/release-package.sh` writes it.
pub fn tarball(build: u64, target: &str) -> String {
    format!("lookingglass-{build}-{target}.tar.gz")
}

/// Checks that `signature` is a signature of `sums` by one of `keys`, with the trusted comment
/// `lookingglass build=<build> commit=<40 hex digits>`, and returns the commit.
///
/// # Errors
///
/// If the signature cannot be read, no key verifies it, or the comment names another build or no commit.
pub fn verify(sums: &[u8], signature: &str, build: u64, keys: &[PublicKey]) -> Result<String, Error> {
    let signature = Signature::decode(signature).map_err(|_| Error::BadSignatureFile)?;
    if !keys.iter().any(|key| key.verify(sums, &signature, false).is_ok()) {
        return Err(Error::Unsigned);
    }
    let comment = signature.trusted_comment();
    let wrong = || Error::WrongBuild {
        build,
        found: format!("'{}'", comment.chars().take(80).collect::<String>()),
    };
    let rest = comment.strip_prefix("lookingglass build=").ok_or_else(wrong)?;
    let (number, commit) = rest.split_once(" commit=").ok_or_else(wrong)?;
    if number != build.to_string() {
        return Err(wrong());
    }
    if commit.len() != 40 || !commit.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(wrong());
    }
    Ok(commit.to_owned())
}

/// The SHA-256 that `sums` lists for `name`: one line `<64 hex digits>  <name>`, and only one.
///
/// # Errors
///
/// If no line names it, more than one does, or the digest is not 64 lowercase hex digits.
pub fn listed(sums: &str, name: &str) -> Result<String, Error> {
    let mut found = sums.lines().filter_map(|line| {
        let (digest, file) = line.split_once("  ")?;
        (file == name).then_some(digest)
    });
    let not_listed = || Error::NotListed(name.to_owned());
    let digest = found.next().ok_or_else(not_listed)?;
    if found.next().is_some() || digest.len() != 64 || !digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(not_listed());
    }
    Ok(digest.to_owned())
}

/// Where releases are fetched from: the published URL, or the tests' loopback server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The releases URL, with no trailing slash.
    base: String,
    /// Whether it is the loopback server, which speaks plain HTTP.
    loopback: bool,
}

impl Source {
    /// The published URL, unless `LG_UPDATE_URL` names the loopback server.
    ///
    /// # Errors
    ///
    /// If `LG_UPDATE_URL` is set to anything but `http://127.0.0.1:<port>`.
    pub fn from_env() -> Result<Self, Error> {
        match std::env::var(URL_VAR) {
            Ok(url) if !url.is_empty() => Self::loopback(&url),
            _ => Ok(Self {
                base: RELEASES.to_owned(),
                loopback: false,
            }),
        }
    }

    /// The loopback server at `url`, which must be `http://127.0.0.1:<port>`.
    ///
    /// # Errors
    ///
    /// If it is anything else.
    pub fn loopback(url: &str) -> Result<Self, Error> {
        let port = url.strip_prefix("http://127.0.0.1:").ok_or(Error::Url)?;
        if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Url);
        }
        Ok(Self {
            base: url.to_owned(),
            loopback: true,
        })
    }

    /// The arguments every request starts with: no `.curlrc`, errors shown, the one protocol allowed, through
    /// redirects too, and a time limit.
    fn curl(&self) -> Command {
        let mut command = Command::new(CURL);
        command.args(["-q", "-sS", "--connect-timeout", "20", "--max-time", MAX_TIME]);
        if self.loopback {
            command.args(["--proto", "=http", "--proto-redir", "=http"]);
        } else {
            command.args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"]);
        }
        command
    }

    /// The build `releases/latest` redirects to.
    ///
    /// # Errors
    ///
    /// If the request fails or does not redirect to `<base>/tag/build-<N>`.
    pub fn latest_build(&self) -> Result<u64, Error> {
        let url = format!("{}/latest", self.base);
        let output = self
            .curl()
            .args(["-o", "/dev/null", "-w", "%{http_code} %{redirect_url}", &url])
            .output()
            .map_err(|error| download("the latest release", &error.to_string()))?;
        if !output.status.success() {
            return Err(download("the latest release", &stderr(&output.stderr)));
        }
        let written = String::from_utf8_lossy(&output.stdout);
        let (code, location) = written.split_once(' ').ok_or(Error::NoLatest)?;
        if !code.starts_with('3') {
            return Err(Error::NoLatest);
        }
        let tag = location
            .strip_prefix(&format!("{}/tag/build-", self.base))
            .ok_or(Error::NoLatest)?;
        if tag.is_empty() || tag.starts_with('0') || !tag.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::NoLatest);
        }
        tag.parse().map_err(|_| Error::NoLatest)
    }

    /// One small asset of `build`, at most [`SMALL_FILE`] bytes, following redirects.
    fn small(&self, build: u64, file: &str) -> Result<Vec<u8>, Error> {
        let url = format!("{}/download/build-{build}/{file}", self.base);
        let what = format!("{file} of build {build}");
        let output = self
            .curl()
            .args(["-fL", "--max-filesize", &SMALL_FILE.to_string(), "-o", "-", &url])
            .output()
            .map_err(|error| download(&what, &error.to_string()))?;
        if !output.status.success() {
            return Err(download(&what, &stderr(&output.stderr)));
        }
        if output.stdout.len() > SMALL_FILE {
            return Err(download(&what, "it is too large"));
        }
        Ok(output.stdout)
    }

    /// The latest release, checked: signed by one of `keys` for its own build, with a tarball for `target`.
    ///
    /// # Errors
    ///
    /// If any download fails, or any check of [`verify`] and [`listed`].
    pub fn latest(&self, keys: &[PublicKey], target: &str) -> Result<Release, Error> {
        let build = self.latest_build()?;
        let sums = self.small(build, "SHA256SUMS")?;
        let signature = self.small(build, "SHA256SUMS.minisig")?;
        let signature = String::from_utf8(signature).map_err(|_| Error::BadSignatureFile)?;
        let commit = verify(&sums, &signature, build, keys)?;
        let tarball = tarball(build, target);
        let sha256 = listed(&String::from_utf8_lossy(&sums), &tarball)?;
        Ok(Release {
            build,
            commit,
            tarball,
            sha256,
        })
    }

    /// Downloads `release`, checks it and unpacks it as `<releases>/<build>`; returns the path of its binary. A
    /// release already there is used again if its binary still reports the build and commit.
    ///
    /// # Errors
    ///
    /// If the download fails, the tarball is not the signed one or holds anything but files and directories under
    /// its own name, the binary does not report the signed build and commit, or a file cannot be written. Nothing
    /// is then left under `releases`.
    pub fn stage(&self, release: &Release, releases: &Path) -> Result<PathBuf, Error> {
        let write = |error: io::Error| Error::Write {
            dir: releases.display().to_string(),
            why: error.to_string(),
        };
        let home = releases.join(release.build.to_string());
        let binary = home.join("lookingglass");
        if reports(&binary, release) && share_matches(&home) {
            return Ok(binary);
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(releases)
            .map_err(write)?;
        let staging = Staging::new(releases).map_err(write)?;
        let tarball = staging.0.join(&release.tarball);
        self.tarball(release, &tarball)?;
        if digest(&tarball).map_err(write)? != release.sha256 {
            return Err(Error::BadChecksum(release.tarball.clone()));
        }
        let name = release.tarball.trim_end_matches(".tar.gz");
        unpack(&tarball, name, &staging.0).map_err(|why| Error::BadTarball {
            tarball: release.tarball.clone(),
            why,
        })?;
        let unpacked = staging.0.join(name);
        if !reports(&unpacked.join("lookingglass"), release) {
            return Err(Error::BadBinary(release.tarball.clone()));
        }
        if !share_matches(&unpacked) {
            return Err(Error::BadShare(release.tarball.clone()));
        }
        if home.exists() {
            // It is not a whole release, so it was refused when it was last asked to serve.
            fs::remove_dir_all(&home).map_err(write)?;
        }
        fs::rename(&unpacked, &home).map_err(write)?;
        Ok(binary)
    }

    /// Downloads the tarball of `release` to `to`.
    fn tarball(&self, release: &Release, to: &Path) -> Result<(), Error> {
        let url = format!("{}/download/build-{}/{}", self.base, release.build, release.tarball);
        let output = self
            .curl()
            .args(["-fL", "--max-time", TARBALL_TIME])
            .args(["--max-filesize", &TARBALL.to_string(), "-o"])
            .arg(to)
            .arg(&url)
            .output()
            .map_err(|error| download(&release.tarball, &error.to_string()))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(download(&release.tarball, &stderr(&output.stderr)))
        }
    }
}

/// A private directory a release is unpacked in, removed with whatever is left in it.
#[derive(Debug)]
struct Staging(PathBuf);

impl Staging {
    /// A new one in `releases`, on the same file system, so that the last step is a rename.
    fn new(releases: &Path) -> io::Result<Self> {
        sweep(releases);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let dir = releases.join(format!(".staging.{}.{nanos}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self(dir))
    }
}

/// Removes the staging directories that a process killed an hour or more ago left behind.
fn sweep(releases: &Path) {
    for entry in fs::read_dir(releases).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > Duration::from_secs(3600)));
        if old && entry.file_name().to_string_lossy().starts_with(".staging.") {
            let _ignored = fs::remove_dir_all(entry.path());
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ignored = fs::remove_dir_all(&self.0);
    }
}

/// The SHA-256 of a file, in lowercase hex.
fn digest(path: &Path) -> io::Result<String> {
    use std::fmt::Write as _;
    let mut file = fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(buffer.get(..read).unwrap_or_default());
    }
    let mut hex = String::with_capacity(64);
    for byte in hash.finalize() {
        let _ignored = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Unpacks `tarball` into `into`, taking only plain files and directories under `<name>/`. Files are created and
/// never replaced, with modes of this function's choosing: 0700 for what the tarball marks executable, else 0600.
fn unpack(tarball: &Path, name: &str, into: &Path) -> Result<(), String> {
    let unreadable = |error: io::Error| format!("it cannot be unpacked: {error}");
    let file = fs::File::open(tarball).map_err(unreadable)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file).take(UNPACKED));
    for entry in archive.entries().map_err(unreadable)? {
        let mut entry = entry.map_err(unreadable)?;
        let path = entry.path().map_err(unreadable)?.into_owned();
        let mut parts = path.components();
        let inside = parts.next() == Some(Component::Normal(name.as_ref()))
            && parts.all(|part| matches!(part, Component::Normal(_)));
        if !inside {
            return Err(format!("it holds an entry outside {name}/"));
        }
        let to = into.join(&path);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&to)
                .map_err(unreadable)?;
        } else if kind.is_file() {
            if let Some(parent) = to.parent() {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(unreadable)?;
            }
            let executable = entry.header().mode().map_err(unreadable)? & 0o111 != 0;
            let mut out = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if executable { 0o700 } else { 0o600 })
                .open(&to)
                .map_err(unreadable)?;
            io::copy(&mut entry, &mut out).map_err(unreadable)?;
        } else {
            return Err("it holds a link or a special file".to_owned());
        }
    }
    Ok(())
}

/// Whether `binary` says it is `release`: its build, from its commit, with unmodified sources.
fn reports(binary: &Path, release: &Release) -> bool {
    built_from(binary).is_some_and(|(build, commit)| build == release.build && commit == release.commit)
}

/// Whether the `share/` in `home` came with the binary beside it.
fn share_matches(home: &Path) -> bool {
    let line = crate::process::within(
        Command::new(home.join("lookingglass")).args(["--color", "never", "version"]),
        Some(VERSION_TIME),
    );
    fs::read_to_string(home.join("share").join(SHARE_STAMP))
        .is_ok_and(|stamp| line.is_some_and(|line| line.success && line.text() == stamp.trim_end()))
}

/// Makes sure the Node that the release of `binary` pins is in `cache`, by its own `lg_tools_node` (lib/tools.sh).
/// Its builds would fail without it, and the selfcheck does not build.
///
/// # Errors
///
/// If it cannot be had, with what the script said last.
pub fn fetch_node(binary: &Path, cache: &Path) -> Result<(), String> {
    let share = binary.with_file_name("share");
    let script = r#"set -eu; for lib in util versions tools; do . "$LG_ROOT/lib/$lib.sh"; done; lg_tools_node"#;
    let output = Command::new("/bin/sh")
        .args(["-c", script])
        .env("LG_ROOT", &share)
        .env("LG_CACHE", cache)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run /bin/sh: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "the Node this release needs could not be installed: {}",
        said.lines().last().unwrap_or("no reason given")
    ))
}

/// The build number `binary` reports. A build from modified sources is 0, older than every release.
pub fn running_build(binary: &Path) -> Option<u64> {
    version_of(binary)?.get("build")?.as_u64()
}

/// What `binary` prints for `version --json`, or `None` if it does not run.
fn version_of(binary: &Path) -> Option<serde_json::Value> {
    let ran = crate::process::within(Command::new(binary).args(["version", "--json"]), Some(VERSION_TIME))?;
    serde_json::from_str(ran.text_if_ok()).ok()
}

/// The build and commit `binary` reports, or `None` if it does not run, was built from
/// modified sources, or does not know its commit.
fn built_from(binary: &Path) -> Option<(u64, String)> {
    let document = version_of(binary)?;
    if document.get("dirty")?.as_bool()? {
        return None;
    }
    Some((
        document.get("build")?.as_u64()?,
        document.get("commit")?.as_str()?.to_owned(),
    ))
}

/// A [`Error::Download`].
fn download(what: &str, why: &str) -> Error {
    Error::Download {
        what: what.to_owned(),
        why: why.to_owned(),
    }
}

/// The first line of what `curl` wrote to standard error, or a fixed phrase when it wrote nothing.
fn stderr(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        "curl failed".to_owned()
    } else {
        line.chars().take(200).collect()
    }
}

/// The document `update check --json` prints.
#[derive(Debug, Serialize)]
pub struct Report {
    /// Always [`SCHEMA`].
    pub schema: u32,
    /// This binary's build.
    pub running: u64,
    /// The latest release, when it passed every check.
    pub latest: Option<Release>,
    /// Whether that release is newer than this binary.
    pub newer: bool,
    /// Why there is no `latest`, when there is none.
    pub error: Option<String>,
}

impl Report {
    /// The report for this binary's build `running`, given what [`Source::latest`] returned.
    pub fn new(running: u64, latest: Result<Release, Error>) -> Self {
        match latest {
            Ok(release) => Self {
                schema: SCHEMA,
                running,
                newer: release.build > running,
                latest: Some(release),
                error: None,
            },
            Err(error) => Self {
                schema: SCHEMA,
                running,
                latest: None,
                newer: false,
                error: Some(error.to_string()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build 53's published `SHA256SUMS` and its signature, made by the key committed in `src/release-keys.pub`.
    const SUMS_53: &str = include_str!("../tests/fixtures/release-53/SHA256SUMS");
    const SIG_53: &str = include_str!("../tests/fixtures/release-53/SHA256SUMS.minisig");
    const COMMIT_53: &str = "939bcc153cb6667a36ed0ff6f3065693163f04de";

    /// A well-formed key that did not sign anything here.
    const OTHER_KEY: &str = "RWQBAgMEBQYHCGRlZmdoaWprbG1ub3BxcnN0dXZ3eHl6e3x9fn+AgYKD";

    #[test]
    fn the_committed_key_is_compiled_in() {
        assert_eq!(keys().expect("the committed key parses").len(), 1);
    }

    #[test]
    fn key_files_with_no_key_too_many_or_a_bad_line_are_refused() {
        assert!(matches!(parse_keys("# only a comment\n\n"), Err(Error::Keys(_))));
        let three = format!("{OTHER_KEY}\n{OTHER_KEY}\n{OTHER_KEY}\n");
        assert!(matches!(parse_keys(&three), Err(Error::Keys(_))));
        assert!(matches!(parse_keys("RWnotakey\n"), Err(Error::Keys(_))));
        assert_eq!(parse_keys(&format!("# a\n{OTHER_KEY}\n")).map(|k| k.len()), Ok(1));
    }

    #[test]
    fn build_53_verifies_against_the_committed_key() {
        let keys = keys().expect("keys");
        assert_eq!(verify(SUMS_53.as_bytes(), SIG_53, 53, &keys), Ok(COMMIT_53.to_owned()));
    }

    #[test]
    fn a_signature_offered_for_another_build_is_refused() {
        let keys = keys().expect("keys");
        assert!(matches!(
            verify(SUMS_53.as_bytes(), SIG_53, 54, &keys),
            Err(Error::WrongBuild { build: 54, .. })
        ));
    }

    #[test]
    fn a_changed_checksum_file_is_refused() {
        let keys = keys().expect("keys");
        let tampered = SUMS_53.replacen('3', "4", 1);
        assert_eq!(verify(tampered.as_bytes(), SIG_53, 53, &keys), Err(Error::Unsigned));
    }

    #[test]
    fn a_key_that_is_not_committed_verifies_nothing() {
        let other = parse_keys(OTHER_KEY).expect("a key");
        assert_eq!(verify(SUMS_53.as_bytes(), SIG_53, 53, &other), Err(Error::Unsigned));
    }

    #[test]
    fn a_signature_file_that_is_not_one_is_refused() {
        let keys = keys().expect("keys");
        assert_eq!(
            verify(SUMS_53.as_bytes(), "not a signature", 53, &keys),
            Err(Error::BadSignatureFile)
        );
    }

    #[test]
    fn the_tarball_must_be_listed_once_with_a_sha256() {
        let name = tarball(53, "aarch64-apple-darwin");
        assert_eq!(name, "lookingglass-53-aarch64-apple-darwin.tar.gz");
        assert_eq!(
            listed(SUMS_53, &name).as_deref(),
            Ok("64b5d0dc423a59d72258bd75102978fd3f81b13c745fff96d7fd8e8751187389")
        );
        assert!(listed(SUMS_53, &tarball(53, "riscv64gc-unknown-linux-gnu")).is_err());
        let twice = format!("{SUMS_53}{SUMS_53}");
        assert!(listed(&twice, &name).is_err());
        assert!(listed(&format!("ABC  {name}\n"), &name).is_err());
    }

    #[test]
    fn only_a_loopback_url_may_replace_the_releases_url() {
        assert!(Source::loopback("http://127.0.0.1:8080").is_ok());
        for bad in [
            "https://example.com",
            "http://127.0.0.1:",
            "http://127.0.0.1:80/x",
            "http://localhost:80",
            "http://127.0.0.1:123456",
            "http://127.0.0.10:80",
        ] {
            assert_eq!(Source::loopback(bad), Err(Error::Url), "{bad}");
        }
    }

    #[test]
    fn the_report_says_newer_only_for_a_greater_build() {
        let release = |build| Release {
            build,
            commit: COMMIT_53.into(),
            tarball: tarball(build, "t"),
            sha256: String::new(),
        };
        assert!(Report::new(52, Ok(release(53))).newer);
        assert!(!Report::new(53, Ok(release(53))).newer);
        assert!(!Report::new(54, Ok(release(53))).newer);
        let failed = Report::new(53, Err(Error::NoLatest));
        assert!(!failed.newer);
        assert!(failed.latest.is_none());
        assert!(failed.error.is_some());
    }
}
