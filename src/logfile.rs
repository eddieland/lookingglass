//! The service log under launchd: `serve` rotates it, because nothing else does.
//!
//! launchd opens the file when it starts the job and never rotates it. `serve` updates itself without stopping, so
//! a start may not come for months. When the file is over [`MAX`], it is renamed to `….log.1` (replacing the one
//! before), a new file takes its place, and standard output and error are pointed at that. A build that is running
//! keeps writing to the old one. The descriptors survive a handover, and the next start by launchd opens the new file.
//!
//! The log holds the logins of refused requests, so it is made private to the service's account too.

use std::fs::{self, File};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

/// Above this many bytes the log is moved aside.
pub const MAX: u64 = 5 * 1024 * 1024;

/// `file` with `.1` after its name: where the log before this one is.
pub fn aside(file: &Path) -> PathBuf {
    let mut name = file.to_path_buf().into_os_string();
    name.push(".1");
    PathBuf::from(name)
}

/// Whether `descriptor` is open on the file at `path`.
fn is_open_on(descriptor: BorrowedFd<'_>, path: &fs::Metadata) -> bool {
    descriptor
        .try_clone_to_owned()
        .and_then(|owned| File::from(owned).metadata())
        .is_ok_and(|open| (open.dev(), open.ino()) == (path.dev(), path.ino()))
}

/// Makes the log at `file` private, and rotates it if it is over `max` bytes. Says whether it did.
///
/// Does nothing unless this process's standard error is that file: run by hand, `serve` logs to the terminal and the
/// file is another's.
///
/// # Errors
///
/// If the new file cannot be put in place. The old one then goes on being written.
pub fn tend(file: &Path, max: u64) -> io::Result<bool> {
    let Ok(meta) = fs::metadata(file) else {
        return Ok(false);
    };
    let (out, err) = (io::stdout(), io::stderr());
    if !meta.is_file() || !is_open_on(err.as_fd(), &meta) {
        return Ok(false);
    }
    if meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
    }
    if meta.len() <= max {
        return Ok(false);
    }
    let out_too = is_open_on(out.as_fd(), &meta);
    fs::rename(file, aside(file))?;
    let opened = fs::OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(file);
    let new = match opened {
        Ok(new) => new,
        Err(error) => {
            let _ignored = fs::rename(aside(file), file);
            return Err(error);
        }
    };
    rustix::stdio::dup2_stderr(&new)?;
    if out_too {
        rustix::stdio::dup2_stdout(&new)?;
    }
    Ok(true)
}
