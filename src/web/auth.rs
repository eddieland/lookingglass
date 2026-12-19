//! Who may come in: the auth check of design/http.md, "Auth".
//!
//! Every request passes through an [`Auth`] before anything is served. The one implementation reads the
//! `Tailscale-User-Login` header that `tailscale serve` sets, and lets in exactly the logins in `ALLOWED_LOGINS`.

use http::HeaderMap;

/// The name of the header `tailscale serve` sets on every request it proxies from a user-owned device.
pub const LOGIN_HEADER: &str = "tailscale-user-login";

/// A login that an [`Auth`] let in. Only this module can make one, so a handler that takes a `Login` cannot be
/// reached by a request that was not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login(String);

impl Login {
    /// The login, as the header gave it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The auth check: `Some(login)` lets the request in, `None` is a 403.
pub trait Auth: Send + Sync + 'static {
    /// Decides from the request's headers alone.
    fn check(&self, headers: &HeaderMap) -> Option<Login>;
}

/// The `Tailscale-User-Login` check: exactly one such field, not empty, no comma, byte-equal to an allowed login.
#[derive(Debug, Clone)]
pub struct TailscaleHeader {
    allowed: Vec<Vec<u8>>,
}

impl TailscaleHeader {
    /// The check for these logins. The config check has already limited them to `A-Z a-z 0-9 @ . _ + -`; an empty
    /// one is dropped here as well, so it can never match.
    pub fn new<'a>(logins: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            allowed: logins
                .into_iter()
                .filter(|login| !login.is_empty())
                .map(|login| login.as_bytes().to_vec())
                .collect(),
        }
    }
}

impl Auth for TailscaleHeader {
    fn check(&self, headers: &HeaderMap) -> Option<Login> {
        let mut fields = headers.get_all(LOGIN_HEADER).iter();
        let field = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        // The parser drops the blanks before a value; Go's also drops those after it, and so does this.
        let value = field.as_bytes().trim_ascii_end();
        if value.is_empty() || value.contains(&b',') {
            return None;
        }
        if !self.allowed.iter().any(|login| login.as_slice() == value) {
            return None;
        }
        // An allowed login is ASCII, so this never replaces a byte.
        Some(Login(String::from_utf8_lossy(value).into_owned()))
    }
}

/// What the access log records as the login: every value of the header joined with `,`, as Caddy's placeholder
/// was, allowed or not. Bytes outside ASCII are replaced, so the log stays text.
pub fn logged(headers: &HeaderMap) -> String {
    headers
        .get_all(LOGIN_HEADER)
        .iter()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).trim_end().to_owned())
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    fn headers(values: &[&[u8]]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for value in values {
            map.append(LOGIN_HEADER, HeaderValue::from_bytes(value).expect("a header value"));
        }
        map
    }

    fn allows(values: &[&[u8]]) -> bool {
        TailscaleHeader::new(["someone@example.com", "other@example.com"])
            .check(&headers(values))
            .is_some()
    }

    #[test]
    fn exactly_one_allowed_login_comes_in() {
        assert!(allows(&[b"someone@example.com"]), "an allowed login");
        assert!(allows(&[b"other@example.com"]), "the other allowed login");
        assert!(allows(&[b"someone@example.com  "]), "blanks after it, which Go drops");
        let login = TailscaleHeader::new(["someone@example.com"])
            .check(&headers(&[b"someone@example.com"]))
            .expect("let in");
        assert_eq!(login.as_str(), "someone@example.com", "the login is the header's");
    }

    #[test]
    fn everything_else_is_refused() {
        let refused: &[(&[&[u8]], &str)] = &[
            (&[], "no header"),
            (&[b""], "an empty header"),
            (&[b"someone@example"], "a prefix"),
            (&[b"someone@example.com.evil"], "a superset"),
            (&[b"Someone@Example.com"], "another case"),
            (
                &[b"someone@example.com", b"someone@example.com"],
                "the right login twice",
            ),
            (&[b"someone@example.com", b"mallory@example.com"], "two fields"),
            (
                &[b"mallory@example.com", b"someone@example.com"],
                "two fields, the other order",
            ),
            (&[b"someone@example.com,other@example.com"], "two logins in one field"),
            (&[b"someone@example.com,"], "a trailing comma"),
            (&[b"*"], "a star"),
            (&[b".*"], "a pattern"),
            (&[b"{args[0]}"], "a placeholder"),
            (&[b"someone@example.com\xe9"], "a byte outside ASCII"),
            (&[b"\tsomeone@example.com x"], "a word after it"),
        ];
        for (values, why) in refused {
            assert!(!allows(values), "{why} is refused");
        }
    }

    #[test]
    fn an_empty_allow_list_lets_no_one_in() {
        let none = TailscaleHeader::new([""]);
        assert!(none.check(&headers(&[b""])).is_none(), "an empty login never matches");
    }

    #[test]
    fn the_log_has_every_value() {
        assert_eq!(logged(&headers(&[])), "", "no header");
        assert_eq!(logged(&headers(&[b"a@b", b"c@d"])), "a@b,c@d", "joined, as Caddy did");
    }
}
