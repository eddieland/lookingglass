//! The path check of design/http.md: what a request's path may be before the router sees it.
//!
//! Caddy cleans a path (`/a/./b`, `/a//b`, `/a/x/../b`) and serves the result. This server refuses such a path
//! instead, along with an encoded `/`, `\` or NUL and any segment that starts with a dot, so a request can only
//! ever name a file by its one plain spelling.

/// The decoded path, or `None` for a 404. `raw` is the path of an origin-form target, without its query.
pub fn check(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix('/')?;
    let mut decoded = String::with_capacity(raw.len());
    let segments: Vec<&str> = rest.split('/').collect();
    let last = segments.len() - 1;
    for (index, segment) in segments.iter().enumerate() {
        decoded.push('/');
        if segment.is_empty() {
            // Only the last segment may be empty: `/` and a trailing slash.
            if index == last {
                continue;
            }
            return None;
        }
        let plain = decode(segment)?;
        if plain.starts_with('.') || plain.contains(['/', '\\', '\0']) {
            return None;
        }
        decoded.push_str(&plain);
    }
    Some(decoded)
}

/// Percent-decodes one segment once. `None` for a malformed escape or a result that is not UTF-8.
fn decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(byte);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

const fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_pass_decoded() {
        let passed = [
            ("/", "/"),
            ("/notes/", "/notes/"),
            ("/notes/a%20page", "/notes/a page"),
            ("/notes/sub/", "/notes/sub/"),
            ("/notes/caf%C3%A9", "/notes/café"),
            ("/a.b/c..d", "/a.b/c..d"),
        ];
        for (raw, want) in passed {
            assert_eq!(check(raw).as_deref(), Some(want), "{raw}");
        }
    }

    #[test]
    fn ambiguous_paths_are_refused() {
        let refused = [
            ("", "no leading slash"),
            ("notes", "no leading slash"),
            ("*", "an asterisk target"),
            ("//", "an empty segment"),
            ("/notes//page", "an empty segment"),
            ("/notes/./page", "a dot segment"),
            ("/notes/../etc", "a dot-dot segment"),
            ("/%2e%2e/etc", "an encoded dot-dot"),
            ("/notes/%2E", "an encoded dot"),
            ("/notes/.secret", "a dotfile"),
            ("/notes/%2esecret", "an encoded dotfile"),
            ("/notes/a%2Fb", "an encoded slash"),
            ("/notes/a%5Cb", "an encoded backslash"),
            ("/notes/a\\b", "a backslash"),
            ("/notes/a%00", "an encoded NUL"),
            ("/notes/%", "a cut escape"),
            ("/notes/%4", "a cut escape"),
            ("/notes/%zz", "a bad escape"),
            ("/notes/%ff", "not UTF-8"),
        ];
        for (raw, why) in refused {
            assert_eq!(check(raw), None, "{why}: {raw}");
        }
    }
}
