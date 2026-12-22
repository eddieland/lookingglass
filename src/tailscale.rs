//! Reading what tailscale says: ports of the `node -e` parsers in `lib/tailscale.sh`.
//!
//! `lg_ts_status`, `lg_ts_funnel`, `lg_ts_serve_match` and `lg_ts_serve_describe` keep their JavaScript semantics
//! where a malformed document could tell them apart: a missing field and `null` read alike, `x || {}` takes any
//! falsy value, and a document's keys keep their order.
//!
//! Nothing here runs tailscale or changes anything. The login link a logged-out node reports is never returned.

use serde_json::{Map, Value};

/// The fields of `tailscale status --json` the doctor uses, as `lg_ts_status` words them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the words lg_ts_status prints, each a yes or no"
)]
pub struct Status {
    /// `BackendState`, such as `Running` or `NeedsLogin`, or `-`.
    pub state: String,
    /// Whether the node says it is online.
    pub online: bool,
    /// Whether this node can get a certificate for its ts.net name.
    pub https: bool,
    /// Whether the node is tagged, so its own requests carry no identity header.
    pub tagged: bool,
    /// The node's ts.net name, lower case, or `-`.
    pub host: String,
    /// Whether a login is waiting. The link itself is never kept.
    pub auth_pending: bool,
}

/// Reads `tailscale status --json`. `None` for text that is not a JSON object, which `lg_ts_status` reports as
/// unparseable.
pub fn status(text: &str) -> Option<Status> {
    let doc: Value = serde_json::from_str(text).ok()?;
    if !matches!(doc, Value::Object(_) | Value::Array(_)) {
        return None;
    }
    let me = or_empty(field(&doc, "Self"));
    let mut caps: Vec<Value> = keys(field(me, "CapMap")).into_iter().map(Value::String).collect();
    match field(me, "Capabilities") {
        Some(Value::Array(items)) => caps.extend(items.iter().cloned()),
        Some(other) if truthy(other) => caps.push(other.clone()),
        _ => {}
    }
    let https = caps.iter().any(|cap| cap.as_str() == Some("https")) && length(field(&doc, "CertDomains")) > 0;
    let host = js_string(field(me, "DNSName").filter(|v| truthy(v)).unwrap_or(&Value::Null), "");
    let host = host.strip_suffix('.').unwrap_or(&host).to_lowercase();
    Some(Status {
        state: word(field(&doc, "BackendState"), |s| {
            (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic())
        }),
        online: field(me, "Online") == Some(&Value::Bool(true)),
        https,
        tagged: length(field(me, "Tags")) > 0,
        host: if dns_name(&host) { host } else { "-".to_owned() },
        auth_pending: field(&doc, "AuthURL")
            .and_then(Value::as_str)
            .is_some_and(|url| !url.is_empty()),
    })
}

/// The version in `tailscale status --json`, such as `1.106.4`, or `-`.
pub fn version(text: &str) -> String {
    let doc: Value = serde_json::from_str(text).unwrap_or_default();
    let version = field(&doc, "Version").and_then(Value::as_str).unwrap_or_default();
    let number = version.split(['-', '+']).next().unwrap_or_default();
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if (2..=4).contains(&number.split('.').count()) && number.split('.').all(numeric) {
        number.to_owned()
    } else {
        "-".to_owned()
    }
}

/// The `host:port` names with Funnel on, as `lg_ts_funnel` prints them, one per word. `None` when the serve config
/// cannot be read, which must never pass for "off".
pub fn funnel(text: &str) -> Option<Vec<String>> {
    let doc = parse_serve(text)?;
    if !matches!(doc, Value::Object(_) | Value::Array(_)) {
        return None;
    }
    let mut on = Vec::new();
    scan_funnel(&doc, &mut on);
    let joined = on.join("\n");
    let cleaned: String = joined
        .chars()
        .flat_map(|c| {
            let keep = c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '\n' | '-');
            let n = if keep { 0 } else { c.len_utf16() };
            std::iter::repeat_n('?', n).chain(keep.then_some(c))
        })
        .collect();
    Some(cleaned.split_whitespace().map(str::to_owned).collect())
}

fn scan_funnel(config: &Value, on: &mut Vec<String>) {
    if !matches!(config, Value::Object(_) | Value::Array(_)) {
        return;
    }
    for (host_port, value) in entries(field(config, "AllowFunnel")) {
        if value == &Value::Bool(true) {
            on.push(host_port);
        }
    }
    for (_, foreground) in entries(field(config, "Foreground")) {
        scan_funnel(foreground, on);
    }
}

/// What holds a port in the serve config, from `lg_ts_serve_match`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Serve {
    /// `/` on the port proxies to the target asked about and is the only mount, tailnet only.
    Match,
    /// Nothing is served on the port.
    Absent,
    /// Something else holds the port.
    Foreign,
    /// The serve config cannot be read.
    Error,
}

/// Whether `/` on `port` proxies to `want`, alone and tailnet only.
pub fn serve_match(text: &str, port: &str, want: &str) -> Serve {
    let Some(doc) = parse_serve(text) else {
        return Serve::Error;
    };
    let doc = if truthy(&doc) { doc } else { Value::Object(Map::new()) };
    if !matches!(doc, Value::Object(_) | Value::Array(_)) {
        return Serve::Error;
    }
    let on_port = |host_port: &str| host_port.ends_with(&format!(":{port}"));
    let tcp = field(or_empty(field(&doc, "TCP")), port).filter(|v| truthy(v));
    let webs: Vec<(String, &Value)> = entries(field(&doc, "Web"))
        .into_iter()
        .filter(|(hp, _)| on_port(hp))
        .collect();
    let funnel = entries(field(&doc, "AllowFunnel"))
        .iter()
        .any(|(hp, v)| *v == &Value::Bool(true) && on_port(hp));
    let foreground = entries(field(&doc, "Foreground")).iter().any(|(_, c)| {
        truthy(c)
            && (field(or_empty(field(c, "TCP")), port).is_some_and(truthy)
                || keys(field(c, "Web")).iter().any(|hp| on_port(hp))
                || entries(field(c, "AllowFunnel"))
                    .iter()
                    .any(|(hp, v)| truthy(v) && on_port(hp)))
    });
    if tcp.is_none() && webs.is_empty() && !foreground && !funnel {
        return Serve::Absent;
    }
    let Some(tcp) = tcp else {
        return Serve::Foreign;
    };
    if field(tcp, "HTTPS") != Some(&Value::Bool(true))
        || field(tcp, "TCPForward").is_some_and(truthy)
        || funnel
        || foreground
        || webs.len() != 1
    {
        return Serve::Foreign;
    }
    // `webs[0][1].Handlers` of a null mount throws in the JavaScript, which the shell reads as unparseable.
    let Some((_, web)) = webs.first() else {
        return Serve::Foreign;
    };
    if matches!(web, Value::Null) {
        return Serve::Error;
    }
    let handlers = field(web, "Handlers").filter(|v| truthy(v));
    if keys(handlers).len() != 1 {
        return Serve::Foreign;
    }
    let proxy = field(or_empty(field(or_empty(handlers), "/").filter(|v| truthy(v))), "Proxy");
    let normal = |p: &str| {
        let p = p
            .strip_prefix("http://localhost:")
            .map_or_else(|| p.to_owned(), |rest| format!("http://127.0.0.1:{rest}"));
        p.strip_suffix('/').map_or_else(|| p.clone(), str::to_owned)
    };
    let proxy = js_string(proxy.filter(|v| truthy(v)).unwrap_or(&Value::Null), "");
    if normal(&proxy) == normal(want) {
        Serve::Match
    } else {
        Serve::Foreign
    }
}

/// What holds `port`, one line per mount, as `lg_ts_serve_describe` prints it so a refusal can name it.
pub fn serve_describe(text: &str, port: &str) -> Vec<String> {
    let Some(doc) = parse_serve(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    describe(&doc, port, "", &mut out);
    out
}

fn describe(config: &Value, port: &str, place: &str, out: &mut Vec<String>) {
    if !matches!(config, Value::Object(_) | Value::Array(_)) {
        return;
    }
    let on_port = |host_port: &str| host_port.ends_with(&format!(":{port}"));
    if let Some(tcp) = field(or_empty(field(config, "TCP")), port).filter(|v| truthy(v))
        && let Some(forward) = field(tcp, "TCPForward").filter(|v| truthy(v))
    {
        out.push(format!("TCP forward to {}{place}", clean(&js_string(forward, ""))));
    }
    for (host_port, web) in entries(field(config, "Web")) {
        if !on_port(&host_port) {
            continue;
        }
        let web = if truthy(web) { web } else { &Value::Null };
        for (mount, handler) in entries(field(web, "Handlers")) {
            let to = if truthy(handler) {
                let get = |key| field(handler, key).filter(|v| truthy(v));
                match (get("Proxy"), get("Path"), get("Text")) {
                    (Some(proxy), _, _) => format!("proxy {}", js_string(proxy, "")),
                    (None, Some(path), _) => format!("files {}", js_string(path, "")),
                    (None, None, Some(_)) => "a text reply".to_owned(),
                    (None, None, None) => "?".to_owned(),
                }
            } else {
                js_string(handler, "")
            };
            out.push(format!("{} -> {}{place}", clean(&mount), clean(&to)));
        }
    }
    for (host_port, value) in entries(field(config, "AllowFunnel")) {
        if value == &Value::Bool(true) && on_port(&host_port) {
            out.push(format!("Funnel is ON for this port{place}"));
        }
    }
    for (_, foreground) in entries(field(config, "Foreground")) {
        describe(foreground, port, " (a foreground tailscale serve session)", out);
    }
}

/// `JSON.parse(s.trim() === "" ? "{}" : s)`.
fn parse_serve(text: &str) -> Option<Value> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    serde_json::from_str(text).ok()
}

/// `o[key]` for an object; anything else has no fields. A `null` field reads as missing, as `||` would take it.
fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(key).filter(|v| !v.is_null()),
        _ => None,
    }
}

/// `x || {}`.
fn or_empty(value: Option<&Value>) -> &Value {
    static EMPTY: Value = Value::Null;
    value.filter(|v| truthy(v)).unwrap_or(&EMPTY)
}

/// `Object.entries(x || {})` for an object, in the document's order.
fn entries(value: Option<&Value>) -> Vec<(String, &Value)> {
    match value {
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
        _ => Vec::new(),
    }
}

fn keys(value: Option<&Value>) -> Vec<String> {
    entries(value).into_iter().map(|(k, _)| k).collect()
}

/// `(x || []).length > 0` as far as it can be: arrays and strings have a length.
fn length(value: Option<&Value>) -> usize {
    match value {
        Some(Value::Array(items)) => items.len(),
        Some(Value::String(s)) => s.encode_utf16().count(),
        _ => 0,
    }
}

/// JavaScript truthiness.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `String(x)`, with `null` given as `null_text`.
pub(crate) fn js_string(value: &Value, null_text: &str) -> String {
    match value {
        Value::Null => null_text.to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| js_string(item, ""))
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `word(v, re)`: a string the test accepts, else `-`.
fn word(value: Option<&Value>, ok: impl Fn(&str) -> bool) -> String {
    value
        .and_then(Value::as_str)
        .filter(|s| ok(s))
        .map_or_else(|| "-".to_owned(), str::to_owned)
}

/// `/^[a-z0-9]([a-z0-9.-]{0,251}[a-z0-9])?$/`.
fn dns_name(name: &str) -> bool {
    let end = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let bytes = name.as_bytes();
    match bytes {
        [] => false,
        [one] => end(*one),
        [first, middle @ .., last] => {
            end(*first) && end(*last) && middle.len() <= 251 && middle.iter().all(|&b| end(b) || b == b'.' || b == b'-')
        }
    }
}

/// `String(v).replace(/[^\x20-\x7e]/g, "?").slice(0, 200)`: one `?` per UTF-16 unit replaced.
fn clean(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let keep = (' '..='~').contains(&c);
            let n = if keep { 0 } else { c.len_utf16() };
            std::iter::repeat_n('?', n).chain(keep.then_some(c))
        })
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "box.example.ts.net";

    fn web(port: &str, proxy: &str, extra: &str) -> String {
        let doc = serde_json::json!({
            "TCP": { port: { "HTTPS": true } },
            "Web": { format!("{HOST}:{port}"): { "Handlers": { "/": { "Proxy": proxy } } } },
        });
        let text = doc.to_string();
        format!("{}{extra}}}", text.strip_suffix('}').expect("an object"))
    }

    #[test]
    fn status_reads_the_seven_words_it_needs() {
        let running = serde_json::json!({
            "Version": "1.106.4-t1", "BackendState": "Running", "AuthURL": "",
            "Self": { "DNSName": format!("{HOST}."), "Online": true, "CapMap": { "https": null } },
            "CertDomains": [HOST],
        })
        .to_string();
        assert_eq!(
            status(&running),
            Some(Status {
                state: "Running".to_owned(),
                online: true,
                https: true,
                tagged: false,
                host: HOST.to_owned(),
                auth_pending: false,
            }),
            "running"
        );
        let out = serde_json::json!({
            "BackendState": "NeedsLogin", "AuthURL": "https://login.tailscale.com/a/SECRET",
            "Self": { "DNSName": "", "Online": false, "CapMap": {} }, "CertDomains": null,
        })
        .to_string();
        let words = status(&out).expect("parses");
        assert!(words.auth_pending && !words.https && !words.online, "{words:?}");
        assert_eq!(words.host, "-", "no name");
        assert!(!format!("{words:?}").contains("SECRET"), "the link is not kept");
        let tagged = r#"{"BackendState":"Run ning","Self":{"Tags":["tag:x"],"DNSName":"Bad_Name."}}"#;
        let words = status(tagged).expect("parses");
        assert!(words.tagged, "tagged");
        assert_eq!(
            (words.state.as_str(), words.host.as_str()),
            ("-", "-"),
            "odd words are dashes"
        );
        assert_eq!(status("nope"), None, "not JSON");
        assert_eq!(status("3"), None, "not an object");
    }

    #[test]
    fn funnel_lists_every_host_port_it_is_on_for() {
        assert_eq!(funnel(""), Some(vec![]), "an empty config is off");
        assert_eq!(funnel(&web("443", "x", "")), Some(vec![]), "off");
        let on = web(
            "443",
            "x",
            r#","AllowFunnel":{"a:443":true,"b:8443":false},"Foreground":{"s":{"AllowFunnel":{"c d:1":true}}}"#,
        );
        assert_eq!(
            funnel(&on),
            Some(vec!["a:443".to_owned(), "c?d:1".to_owned()]),
            "in order, cleaned"
        );
        assert_eq!(funnel("null"), None, "null cannot be vouched for");
        assert_eq!(funnel("{"), None, "broken");
    }

    #[test]
    fn serve_match_is_the_shells_decision_table() {
        let ours = "http://127.0.0.1:18484";
        assert_eq!(serve_match("", "443", ours), Serve::Absent, "empty");
        assert_eq!(serve_match("{}", "443", ours), Serve::Absent, "nothing");
        assert_eq!(serve_match("null", "443", ours), Serve::Absent, "null reads as {{}}");
        assert_eq!(serve_match(&web("443", ours, ""), "443", ours), Serve::Match, "ours");
        assert_eq!(
            serve_match(&web("443", "http://localhost:18484/", ""), "443", ours),
            Serve::Match,
            "localhost and a slash are the same target"
        );
        assert_eq!(
            serve_match(&web("443", "http://127.0.0.1:9120", ""), "443", ours),
            Serve::Foreign,
            "another"
        );
        assert_eq!(
            serve_match(&web("8443", ours, ""), "443", ours),
            Serve::Absent,
            "another port"
        );
        let funnel = web("443", ours, &format!(r#","AllowFunnel":{{"{HOST}:443":true}}"#));
        assert_eq!(
            serve_match(&funnel, "443", ours),
            Serve::Foreign,
            "Funnel is never ours"
        );
        assert_eq!(serve_match("[", "443", ours), Serve::Error, "broken");
        assert_eq!(serve_match("7", "443", ours), Serve::Error, "a number");
    }

    #[test]
    fn describe_names_what_holds_the_port() {
        let text = web(
            "443",
            "http://127.0.0.1:9120",
            r#","Foreground":{"s":{"TCP":{"443":{"TCPForward":"127.0.0.1:22"}}}}"#,
        );
        assert_eq!(
            serve_describe(&text, "443"),
            vec![
                "/ -> proxy http://127.0.0.1:9120".to_owned(),
                "TCP forward to 127.0.0.1:22 (a foreground tailscale serve session)".to_owned(),
            ],
            "each mount"
        );
        assert_eq!(clean("a\u{1F600}b\n"), "a??b?", "an astral character is two units");
    }
}
