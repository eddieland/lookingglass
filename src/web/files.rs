//! Files, as design/http.md "Files" and "Caching, ranges, compression" serve them.
//!
//! A file is found under a root that has already been resolved to its real path, and is served only when its own
//! real path is inside that root: a symlink that leads out of a build is a miss. It is read whole from the file
//! that was checked, so a build swapped in the middle of a request is never mixed with the one before it.

use std::fs::{self, Metadata};
use std::io::Write as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use http::header::{self, HeaderMap, HeaderValue};
use http::{Method, StatusCode};

/// Text responses at least this long are compressed when the client accepts gzip.
const GZIP_MIN: usize = 512;

/// What a path names under a root.
#[derive(Debug)]
pub enum Lookup {
    /// A regular file inside the root, read. Boxed: its metadata is large on Linux.
    File(Box<Found>),
    /// A directory inside the root.
    Dir,
    /// Nothing, or something outside the root, or something that is neither.
    Missing,
}

/// A file that was found and read.
#[derive(Debug)]
pub struct Found {
    path: PathBuf,
    meta: Metadata,
    bytes: Vec<u8>,
}

/// Looks `relative` up under `root`, which must be a real path (no symlink in it).
pub fn lookup(root: &Path, relative: &str) -> Lookup {
    let Ok(real) = fs::canonicalize(root.join(relative)) else {
        return Lookup::Missing;
    };
    if !real.starts_with(root) {
        return Lookup::Missing;
    }
    let Ok(meta) = fs::metadata(&real) else {
        return Lookup::Missing;
    };
    if meta.is_dir() {
        return Lookup::Dir;
    }
    if !meta.is_file() {
        return Lookup::Missing;
    }
    // Read from the path just checked. A swap between the check and the read replaces the link `current`, never
    // this real path inside a published version.
    fs::read(&real).map_or(Lookup::Missing, |bytes| {
        Lookup::File(Box::new(Found {
            path: real,
            meta,
            bytes,
        }))
    })
}

/// The type of a file, from a fixed table of extensions. No sniffing: anything else is a stream of bytes.
pub fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map_or_default(str::to_ascii_lowercase);
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "xml" => "text/xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn compressible(kind: &str) -> bool {
    kind.starts_with("text/") || kind == "application/json" || kind == "image/svg+xml"
}

/// A response's status, headers and body, before the common headers are added.
#[derive(Debug)]
pub struct Reply {
    /// The status.
    pub status: StatusCode,
    /// The headers this layer sets.
    pub headers: HeaderMap,
    /// The body.
    pub body: Bytes,
}

impl Reply {
    /// An empty reply with this status.
    pub fn empty(status: StatusCode) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Bytes::new(),
        }
    }

    fn set(&mut self, name: header::HeaderName, value: &str) {
        if let Ok(value) = HeaderValue::from_str(value) {
            self.headers.insert(name, value);
        }
    }
}

/// The strong validator: inode, size and modification time.
fn etag(meta: &Metadata) -> String {
    format!("\"{:x}-{:x}-{:x}\"", meta.ino(), meta.size(), meta.mtime())
}

fn gzip_tag(tag: &str) -> String {
    format!("{}-gzip\"", tag.trim_end_matches('"'))
}

/// Serves a found file as a 200, honouring the request's validators, `Range` and `Accept-Encoding`.
pub fn serve(method: &Method, request: &HeaderMap, file: Found) -> Reply {
    let tag = etag(&file.meta);
    let modified = file.meta.modified().ok();
    let kind = content_type(&file.path);
    let mut reply = Reply::empty(StatusCode::OK);
    reply.set(header::CONTENT_TYPE, kind);
    reply.set(header::ETAG, &tag);
    if let Some(modified) = modified {
        reply.set(header::LAST_MODIFIED, &httpdate::fmt_http_date(modified));
    }
    reply.set(header::ACCEPT_RANGES, "bytes");
    let compress = compressible(kind);
    if compress {
        reply.set(header::VARY, "Accept-Encoding");
    }

    if let Some(status) = precondition(method, request, &tag, modified) {
        reply.status = status;
        reply.headers.remove(header::CONTENT_TYPE);
        return reply;
    }

    let length = file.bytes.len();
    if let Some(range) = wanted_range(request, &tag, modified) {
        match range::parse(range, length) {
            range::Parsed::One(start, end) => {
                reply.status = StatusCode::PARTIAL_CONTENT;
                reply.set(header::CONTENT_RANGE, &format!("bytes {start}-{end}/{length}"));
                reply.body = Bytes::copy_from_slice(file.bytes.get(start..=end).unwrap_or_default());
                return reply;
            }
            range::Parsed::Unsatisfiable => {
                let mut refused = Reply::empty(StatusCode::RANGE_NOT_SATISFIABLE);
                refused.set(header::CONTENT_RANGE, &format!("bytes */{length}"));
                refused.set(header::CONTENT_TYPE, "text/plain; charset=utf-8");
                refused.body = Bytes::from_static(b"416 Range Not Satisfiable");
                return refused;
            }
            range::Parsed::Whole => {}
        }
    }

    if compress
        && length >= GZIP_MIN
        && !request.contains_key(header::RANGE)
        && accepts_gzip(request)
        && let Some(zipped) = gzip(&file.bytes)
    {
        reply.set(header::CONTENT_ENCODING, "gzip");
        reply.set(header::ETAG, &gzip_tag(&tag));
        reply.body = Bytes::from(zipped);
        return reply;
    }
    reply.body = Bytes::from(file.bytes);
    reply
}

/// Serves a found file whole with `status`: a build's own `404.html`. No validator, no range, no compression.
pub fn serve_as(status: StatusCode, file: Found) -> Reply {
    let mut reply = Reply::empty(status);
    reply.set(header::CONTENT_TYPE, content_type(&file.path));
    reply.body = Bytes::from(file.bytes);
    reply
}

/// 412 or 304 when the request's validators say so, in the order of RFC 9110 section 13.2.2.
fn precondition(method: &Method, request: &HeaderMap, tag: &str, modified: Option<SystemTime>) -> Option<StatusCode> {
    let text = |name: header::HeaderName| request.get(name).and_then(|v| v.to_str().ok());
    if let Some(wanted) = text(header::IF_MATCH) {
        if !tags_match(wanted, tag, true) {
            return Some(StatusCode::PRECONDITION_FAILED);
        }
    } else if let (Some(since), Some(modified)) = (text(header::IF_UNMODIFIED_SINCE), modified)
        && httpdate::parse_http_date(since).is_ok_and(|since| seconds(modified) > seconds(since))
    {
        return Some(StatusCode::PRECONDITION_FAILED);
    }
    let read = method == Method::GET || method == Method::HEAD;
    if let Some(wanted) = text(header::IF_NONE_MATCH) {
        if read && (tags_match(wanted, tag, false) || tags_match(wanted, &gzip_tag(tag), false)) {
            return Some(StatusCode::NOT_MODIFIED);
        }
    } else if let (Some(since), Some(modified)) = (text(header::IF_MODIFIED_SINCE), modified)
        && read
        && httpdate::parse_http_date(since).is_ok_and(|since| seconds(modified) <= seconds(since))
    {
        return Some(StatusCode::NOT_MODIFIED);
    }
    None
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether a list of entity tags names `tag`. A strong comparison refuses weak tags.
fn tags_match(list: &str, tag: &str, strong: bool) -> bool {
    list.split(',').map(str::trim).any(|candidate| {
        if candidate == "*" {
            return true;
        }
        candidate
            .strip_prefix("W/")
            .map_or_else(|| candidate == tag, |weak| !strong && weak == tag)
    })
}

/// The `Range` value to honour: none when `If-Range` names another version.
fn wanted_range<'a>(request: &'a HeaderMap, tag: &str, modified: Option<SystemTime>) -> Option<&'a str> {
    let range = request.get(header::RANGE)?.to_str().ok()?;
    if let Some(condition) = request.get(header::IF_RANGE) {
        let condition = condition.to_str().ok()?;
        let current = if condition.starts_with('"') {
            condition == tag
        } else {
            match (httpdate::parse_http_date(condition), modified) {
                (Ok(date), Some(modified)) => seconds(date) == seconds(modified),
                _ => false,
            }
        };
        if !current {
            return None;
        }
    }
    Some(range)
}

/// Whether `Accept-Encoding` takes gzip with a weight above zero.
fn accepts_gzip(request: &HeaderMap) -> bool {
    request
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|coding| {
            let mut parts = coding.split(';').map(str::trim);
            let name = parts.next().unwrap_or_default();
            let refused = parts.any(|p| {
                p.strip_prefix("q=")
                    .is_some_and(|q| q.trim_end_matches('0').trim_end_matches('.') == "0" || q == "0")
            });
            name.eq_ignore_ascii_case("gzip") && !refused
        })
}

fn gzip(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(bytes.len() / 3), Compression::default());
    encoder.write_all(bytes).ok()?;
    encoder.finish().ok()
}

/// `Range: bytes=…` with one range.
pub mod range {
    /// What a `Range` header asks of a body of a given length.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Parsed {
        /// One range, as the first and last byte, inclusive.
        One(usize, usize),
        /// No range can be served from this body: 416.
        Unsatisfiable,
        /// Serve the whole body: several ranges, another unit, or a header that cannot be read.
        Whole,
    }

    /// Reads `value` against a body of `length` bytes.
    pub fn parse(value: &str, length: usize) -> Parsed {
        let Some(spec) = value.trim().strip_prefix("bytes=") else {
            return Parsed::Whole;
        };
        if spec.contains(',') {
            return Parsed::Whole;
        }
        let Some((first, last)) = spec.trim().split_once('-') else {
            return Parsed::Whole;
        };
        let number = |s: &str| {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                Some(s.parse::<usize>().unwrap_or(usize::MAX))
            }
        };
        match (number(first), number(last), first.is_empty()) {
            // bytes=-N: the last N bytes.
            (None, Some(suffix), true) => {
                if suffix == 0 || length == 0 {
                    Parsed::Unsatisfiable
                } else {
                    Parsed::One(length.saturating_sub(suffix), length - 1)
                }
            }
            (Some(start), end, false) if end.is_some() || last.is_empty() => {
                if start >= length {
                    return Parsed::Unsatisfiable;
                }
                let end = end.map_or(length - 1, |end| end.min(length - 1));
                if end < start {
                    Parsed::Whole
                } else {
                    Parsed::One(start, end)
                }
            }
            _ => Parsed::Whole,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ranges() {
            let cases = [
                ("bytes=0-3", 10, Parsed::One(0, 3)),
                ("bytes=5-", 10, Parsed::One(5, 9)),
                ("bytes=-3", 10, Parsed::One(7, 9)),
                ("bytes=-30", 10, Parsed::One(0, 9)),
                ("bytes=2-99", 10, Parsed::One(2, 9)),
                ("bytes=10-", 10, Parsed::Unsatisfiable),
                ("bytes=-0", 10, Parsed::Unsatisfiable),
                ("bytes=0-1,3-4", 10, Parsed::Whole),
                ("bytes=4-2", 10, Parsed::Whole),
                ("items=0-1", 10, Parsed::Whole),
                ("bytes=x-1", 10, Parsed::Whole),
                ("bytes=-", 10, Parsed::Whole),
            ];
            for (value, length, want) in cases {
                assert_eq!(parse(value, length), want, "{value} of {length}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn gzip_is_taken_unless_refused() {
        assert!(accepts_gzip(&request(&[("accept-encoding", "gzip, br")])), "listed");
        assert!(
            accepts_gzip(&request(&[("accept-encoding", "br;q=1, GZIP;q=0.5")])),
            "weighted"
        );
        assert!(!accepts_gzip(&request(&[("accept-encoding", "gzip;q=0")])), "q=0");
        assert!(
            !accepts_gzip(&request(&[("accept-encoding", "gzip;q=0.000")])),
            "q=0.000"
        );
        assert!(!accepts_gzip(&request(&[("accept-encoding", "zstd")])), "not listed");
        assert!(!accepts_gzip(&request(&[])), "no header");
    }

    #[test]
    fn tags() {
        assert!(tags_match("\"a\"", "\"a\"", true), "the same tag");
        assert!(tags_match("\"b\", \"a\"", "\"a\"", true), "in a list");
        assert!(tags_match("*", "\"a\"", true), "a star");
        assert!(tags_match("W/\"a\"", "\"a\"", false), "weak, weakly");
        assert!(!tags_match("W/\"a\"", "\"a\"", true), "weak, strongly");
        assert!(!tags_match("\"b\"", "\"a\"", false), "another tag");
    }

    #[test]
    fn types_come_from_the_table() {
        assert_eq!(
            content_type(Path::new("a/b.HTML")),
            "text/html; charset=utf-8",
            "case is ignored"
        );
        assert_eq!(
            content_type(Path::new("status.json")),
            "application/json",
            "json has no charset"
        );
        assert_eq!(
            content_type(Path::new("blob.xyz")),
            "application/octet-stream",
            "no sniffing"
        );
        assert_eq!(
            content_type(Path::new("README")),
            "application/octet-stream",
            "no extension"
        );
    }
}
