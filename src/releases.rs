//! The applied releases on this box: which one is current, which were tried or rejected, and going back.
//!
//! `releases/` in the checkout holds (design/rust.md, "Update without downtime"):
//!
//! | Name                 | What it is                                                                          |
//! | -------------------- | ----------------------------------------------------------------------------------- |
//! | `<build>/`           | A checked release: the binary and its `share/`                                      |
//! | `current`            | A symlink to the build the launch shim starts, when that is newer than the pin      |
//! | `<build>.tried`      | It was handed over to and has not become current                                    |
//! | `<build>.rejected`   | It crash-looped, could not be run, or was rolled back                               |
//! | `flipped`            | `<build> <epoch seconds>`: when `current` last moved forward                        |
//! | `starts`             | A line for each start since then that no clean stop followed                        |
//!
//! `lib/release.sh` is the shim's half: it reads `current`, counts the starts, and goes back when a release keeps
//! crashing, because a binary that crashes cannot be asked to.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Why a release is not applied again by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// It was handed over to, and did not stay long enough to become current.
    Tried,
    /// It crash-looped, could not be run, or was rolled back.
    Rejected,
}

impl Mark {
    /// The marker file's extension.
    const fn name(self) -> &'static str {
        match self {
            Self::Tried => "tried",
            Self::Rejected => "rejected",
        }
    }
}

/// The directory of applied releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Releases {
    dir: PathBuf,
}

impl Releases {
    /// The releases in `dir`, which need not exist yet.
    pub const fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The releases that the binary at `exe` is one of, and its build; `None` for the pinned or any other binary.
    pub fn of(exe: &Path) -> Option<(Self, u64)> {
        let home = crate::config::share_beside(exe)?.parent()?.to_path_buf();
        let build = home.file_name()?.to_str()?.parse().ok()?;
        Some((Self::new(home.parent()?.to_path_buf()), build))
    }

    /// The directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the binary of `build` is.
    pub fn binary(&self, build: u64) -> PathBuf {
        self.dir.join(build.to_string()).join("lookingglass")
    }

    /// The build `current` points to.
    pub fn current(&self) -> Option<u64> {
        fs::read_link(self.dir.join("current")).ok()?.to_str()?.parse().ok()
    }

    /// The marker of `build`, the stronger one if it has both.
    pub fn mark_of(&self, build: u64) -> Option<Mark> {
        [Mark::Rejected, Mark::Tried]
            .into_iter()
            .find(|mark| self.marker(build, *mark).exists())
    }

    /// Marks `build`.
    ///
    /// # Errors
    ///
    /// If the marker cannot be written.
    pub fn mark(&self, build: u64, mark: Mark) -> io::Result<()> {
        fs::write(self.marker(build, mark), "")
    }

    /// Takes the marks off `build`.
    pub fn unmark(&self, build: u64) {
        for mark in [Mark::Tried, Mark::Rejected] {
            let _ignored = fs::remove_file(self.marker(build, mark));
        }
    }

    fn marker(&self, build: u64, mark: Mark) -> PathBuf {
        self.dir.join(format!("{build}.{}", mark.name()))
    }

    /// The release to go back to from `build`: the newest one before it that has no mark and is newer than `pin`.
    /// `None` means the pinned release.
    pub fn before(&self, build: u64, pin: u64) -> Option<u64> {
        self.builds()
            .into_iter()
            .filter(|other| *other < build && *other > pin)
            .filter(|other| self.mark_of(*other).is_none() && crate::process::executable(&self.binary(*other)))
            .max()
    }

    /// Points `current` at `build`, or removes it, in one step.
    ///
    /// # Errors
    ///
    /// If the symlink cannot be written or removed.
    pub fn point(&self, build: Option<u64>) -> io::Result<()> {
        let current = self.dir.join("current");
        let Some(build) = build else {
            return match fs::remove_file(&current) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        };
        let new = self.dir.join(format!(".current.{}", std::process::id()));
        let _ignored = fs::remove_file(&new);
        std::os::unix::fs::symlink(build.to_string(), &new)?;
        fs::rename(&new, &current)
    }

    /// Makes `build`, which has run well since its handover, the one to start from now on, at `now` (epoch
    /// seconds). Then drops all but it and the release to go back to.
    ///
    /// # Errors
    ///
    /// If `current` cannot be moved. The old one then stays.
    pub fn flip(&self, build: u64, now: u64) -> io::Result<()> {
        // First, so that the shim never sees a new `current` without the time that starts its guard.
        fs::write(self.dir.join("flipped"), format!("{build} {now}\n"))?;
        self.stopped_cleanly();
        self.point(Some(build))?;
        self.unmark(build);
        self.prune(build);
        Ok(())
    }

    /// Forgets the starts the shim counted: a clean stop is no crash.
    pub fn stopped_cleanly(&self) {
        let _ignored = fs::remove_file(self.dir.join("starts"));
    }

    /// Removes the releases before `build`, with their marks, except the newest that can be gone back to.
    fn prune(&self, build: u64) {
        let keep = self.before(build, 0);
        for other in self.builds() {
            if other < build && Some(other) != keep {
                let _ignored = fs::remove_dir_all(self.dir.join(other.to_string()));
                self.unmark(other);
            }
        }
    }

    /// The builds there is a directory for.
    fn builds(&self) -> Vec<u64> {
        fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn with(builds: &[u64]) -> (tempfile::TempDir, Releases) {
        let dir = tempfile::tempdir().expect("a directory");
        let releases = Releases::new(dir.path().join("releases"));
        for build in builds {
            let binary = releases.binary(*build);
            fs::create_dir_all(binary.parent().expect("its directory")).expect("a release");
            fs::write(&binary, "").expect("a binary");
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).expect("chmod");
        }
        (dir, releases)
    }

    #[test]
    fn a_binary_knows_the_release_it_is() {
        let (releases, build) = Releases::of(Path::new("/x/releases/61/lookingglass")).expect("an applied release");
        assert_eq!((releases.dir(), build), (Path::new("/x/releases"), 61));
        assert_eq!(Releases::of(Path::new("/x/.cache/release/l-61-t/lookingglass")), None);
    }

    #[test]
    fn going_back_skips_marked_and_broken_releases_and_stops_at_the_pin() {
        let (_dir, releases) = with(&[60, 61, 62, 63, 64]);
        assert_eq!(releases.before(64, 0), Some(63));
        releases.mark(63, Mark::Rejected).expect("mark");
        releases.mark(62, Mark::Tried).expect("mark");
        assert_eq!(releases.before(64, 0), Some(61));
        fs::remove_file(releases.binary(61)).expect("break it");
        assert_eq!(releases.before(64, 0), Some(60));
        assert_eq!(releases.before(64, 60), None, "the pin is as new");
    }

    #[test]
    fn a_flip_moves_current_starts_the_guard_and_keeps_two() {
        let (_dir, releases) = with(&[60, 61, 62, 63]);
        assert_eq!(releases.current(), None);
        releases.point(Some(61)).expect("point");
        releases.mark(62, Mark::Rejected).expect("mark");
        releases.mark(63, Mark::Tried).expect("mark");
        fs::write(releases.dir().join("starts"), "1\n").expect("starts");
        releases.flip(63, 1000).expect("flip");
        assert_eq!(releases.current(), Some(63));
        assert_eq!(releases.mark_of(63), None);
        assert_eq!(
            fs::read_to_string(releases.dir().join("flipped")).expect("flipped"),
            "63 1000\n"
        );
        assert!(!releases.dir().join("starts").exists());
        let mut left = releases.builds();
        left.sort_unstable();
        assert_eq!(left, [61, 63]);
        assert_eq!(releases.mark_of(62), None, "its mark went with it");
        releases.point(None).expect("back to the pin");
        assert_eq!(releases.current(), None);
        releases.point(None).expect("nothing to remove is fine");
    }
}
