//! The portal's pages from templates (design/live.md, "The pages"): minijinja, with HTML escaping on.
//!
//! A page template, the portal's or a feature's, sees:
//!
//! - `site_title`: `SITE_TITLE`, or `lookingglass`;
//! - `status_interval`: `STATUS_INTERVAL` in seconds, or 60;
//! - `current`: the route of the page being rendered (`/`, `/status`, …), or empty;
//! - `features`: each feature that is on, in name order, with its `name`, `title`, `summary`, `href` (the route,
//!   with a slash unless the feature serves both) and `current` (whether `href` is this page's);
//! - `inline_style`: the portal's stylesheet, for the 403 page alone, whose visitor is refused `/assets/`.
//!
//! It may include the partials in `site/templates` (`{% include "bar.html" %}`) by their plain file names and
//! nothing else. No Rust code here writes markup: the templates do, and every value is escaped as it goes in.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use minijinja::{AutoEscape, Environment, UndefinedBehavior};
use serde::Serialize;

use crate::config::Config;
use crate::feature::{Feature, Slash};

/// Why a page could not be rendered.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// A template or the stylesheet could not be read, or the page written.
    #[error("{0}: {1}")]
    Io(String, io::Error),
    /// The template is wrong: a syntax error, an unknown value or a missing include.
    #[error("{0}")]
    Template(#[from] minijinja::Error),
}

/// What every page is rendered with.
#[derive(Debug, Clone, Serialize)]
pub struct Values {
    site_title: String,
    status_interval: u64,
    current: String,
    features: Vec<Link>,
    inline_style: Option<String>,
}

/// One feature, as the bar and the cards link to it.
#[derive(Debug, Clone, Serialize)]
pub struct Link {
    name: String,
    title: String,
    summary: String,
    href: String,
    current: bool,
}

impl Values {
    /// The values for this config and these features (the ones that are on), for the page at `current`.
    pub fn new(config: &Config, features: &[Feature], current: &str) -> Self {
        let title = config.get("SITE_TITLE").unwrap_or_default();
        let interval = config.get("STATUS_INTERVAL").unwrap_or_default();
        Self {
            site_title: if title.is_empty() {
                "lookingglass".to_owned()
            } else {
                title.to_owned()
            },
            status_interval: interval.parse().unwrap_or(60),
            current: current.to_owned(),
            features: features
                .iter()
                .filter(|f| f.enabled)
                .map(|f| Link {
                    name: f.name.clone(),
                    title: if f.title.is_empty() {
                        f.name.clone()
                    } else {
                        f.title.clone()
                    },
                    summary: f.summary.clone(),
                    href: href(f),
                    current: !current.is_empty() && f.route == current,
                })
                .collect(),
            inline_style: None,
        }
    }

    /// The same values with the stylesheet inline, for the 403 page.
    #[must_use]
    pub fn with_inline_style(mut self, css: String) -> Self {
        // The stylesheet's own last newline: the partial puts the closing tag on a line of its own.
        let css = css.strip_suffix('\n').map(str::to_owned).unwrap_or(css);
        self.inline_style = Some(css);
        self
    }
}

/// `&`, `<`, `>`, `"` and `'` as entities.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Where a feature's links point: its route for `slash = "both"`, the route with a slash otherwise.
fn href(feature: &Feature) -> String {
    match feature.slash {
        Slash::Both => feature.route.clone(),
        Slash::Redirect => format!("{}/", feature.route),
    }
}

/// Renders the template at `page` with `values`, its includes taken from `partials`.
///
/// # Errors
///
/// When a file cannot be read, or the template is wrong. An unknown value is an error, not an empty string.
pub fn render(page: &Path, partials: &Path, values: &Values) -> Result<String, RenderError> {
    let source = fs::read_to_string(page).map_err(|e| RenderError::Io(format!("cannot read {}", page.display()), e))?;
    let name = page.to_string_lossy().into_owned();
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    // Every page and partial is HTML: escape whatever goes in, whatever the name.
    env.set_auto_escape_callback(|_| AutoEscape::Html);
    // The five characters HTML cares about, as the shell escaped them; minijinja's own also escapes `/`.
    env.set_formatter(|out, state, value| {
        if let (AutoEscape::Html, false, Some(text)) = (state.auto_escape(), value.is_safe(), value.as_str()) {
            return out.write_str(&escape(text)).map_err(minijinja::Error::from);
        }
        minijinja::escape_formatter(out, state, value)
    });
    let partials = partials.to_path_buf();
    env.set_loader(move |name| {
        // A plain file name in the partials' directory: no path, no parent, no hidden file.
        let plain = !name.is_empty()
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        if !plain {
            return Ok(None);
        }
        match fs::read_to_string(partials.join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(minijinja::Error::new(
                minijinja::ErrorKind::InvalidOperation,
                format!("cannot read the partial {name}: {error}"),
            )),
        }
    });
    let template = env.template_from_named_str(&name, &source)?;
    let mut out = template.render(minijinja::value::Serde(values))?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// Renders `page` into `out`, through a temporary file and one rename, so no reader sees half a page.
///
/// # Errors
///
/// As [`render`], or when the page cannot be written.
pub fn render_to(page: &Path, partials: &Path, values: &Values, out: &Path) -> Result<(), RenderError> {
    let text = render(page, partials, values)?;
    let tmp = PathBuf::from(format!("{}.tmp.{}", out.display(), std::process::id()));
    let io = |what: &str, path: &Path| {
        let what = format!("cannot {what} {}", path.display());
        move |e| RenderError::Io(what, e)
    };
    fs::write(&tmp, text).map_err(io("write", &tmp))?;
    fs::rename(&tmp, out).map_err(|e| {
        let _ignored = fs::remove_file(&tmp);
        io("put in place", out)(e)
    })
}

/// The files of the portal's own site: what [`site`] copies and renders into `<state>/site`.
const ASSETS: [&str; 3] = ["lg.css", "status.js", "icon.png"];

/// (Re)generates `<state>/site` from `<root>/site`, as `lg_site_build` does.
///
/// The assets are copied and the landing page and error pages rendered into a scratch directory, then each file is
/// renamed into place, so the server never serves half a page and no file is ever missing in between.
///
/// # Errors
///
/// When a template is wrong or a file cannot be read or written. Nothing is put in place then.
pub fn site(root: &Path, state: &Path, config: &Config, features: &[Feature]) -> Result<(), RenderError> {
    let source = root.join("site");
    let templates = source.join("templates");
    let out = state.join("site");
    let tmp = state.join(format!("site.tmp.{}", std::process::id()));
    let io = |what: &str, path: &Path| {
        let what = format!("cannot {what} {}", path.display());
        move |e| RenderError::Io(what, e)
    };
    let _ignored = fs::remove_dir_all(&tmp);
    for dir in [
        tmp.join("assets"),
        tmp.join("errors"),
        out.join("assets"),
        out.join("errors"),
    ] {
        fs::create_dir_all(&dir).map_err(io("create", &dir))?;
    }
    let made = (|| {
        for asset in ASSETS {
            let from = source.join("assets").join(asset);
            fs::copy(&from, tmp.join("assets").join(asset)).map_err(io("copy", &from))?;
        }
        let values = |current: &str| Values::new(config, features, current);
        render_to(
            &templates.join("index.html"),
            &templates,
            &values("/"),
            &tmp.join("index.html"),
        )?;
        for code in ["404", "503"] {
            let page = templates.join(format!("{code}.html"));
            render_to(&page, &templates, &values(""), &tmp.join(format!("errors/{code}.html")))?;
        }
        // A denied visitor is refused /assets/lg.css as well, so the 403 page carries its stylesheet inline.
        let css_path = source.join("assets/lg.css");
        let css = fs::read_to_string(&css_path).map_err(io("read", &css_path))?;
        let denied = values("").with_inline_style(css);
        render_to(
            &templates.join("403.html"),
            &templates,
            &denied,
            &tmp.join("errors/403.html"),
        )?;
        let names = ASSETS
            .iter()
            .map(|a| format!("assets/{a}"))
            .chain(["errors/403.html", "errors/404.html", "errors/503.html", "index.html"].map(str::to_owned));
        for name in names {
            fs::rename(tmp.join(&name), out.join(&name)).map_err(io("put in place", &out.join(&name)))?;
        }
        Ok(())
    })();
    let _ignored = fs::remove_dir_all(&tmp);
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(name: &str, title: &str, slash: Slash) -> Feature {
        Feature {
            name: name.to_owned(),
            route: format!("/{name}"),
            build: "./build.sh".to_owned(),
            interval: 60,
            title: title.to_owned(),
            summary: format!("About {name} & <more>"),
            csp: String::new(),
            slash,
            root_files: Vec::new(),
            fingerprint: None,
            timeout: 60,
            enabled: true,
        }
    }

    fn values(title: &str, current: &str) -> Values {
        Values {
            site_title: title.to_owned(),
            status_interval: 60,
            current: current.to_owned(),
            features: [
                feature("notes", "Notes", Slash::Redirect),
                feature("status", "", Slash::Both),
            ]
            .iter()
            .map(|f| Link {
                name: f.name.clone(),
                title: if f.title.is_empty() {
                    f.name.clone()
                } else {
                    f.title.clone()
                },
                summary: f.summary.clone(),
                href: href(f),
                current: f.route == current,
            })
            .collect(),
            inline_style: None,
        }
    }

    const BAR: &str = r#"<a class="lg-title" href="/">{{ site_title }}</a>
{%- for f in features %}
<a href="{{ f.href }}"{% if f.current %} aria-current="page"{% endif %}>{{ f.title }}</a>
{%- endfor %}"#;

    fn dir_with(page: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a directory");
        fs::write(dir.path().join("bar.html"), BAR).expect("written");
        let page_path = dir.path().join("page.html");
        fs::write(&page_path, page).expect("written");
        (dir, page_path)
    }

    #[test]
    fn values_are_escaped_and_the_bar_marks_the_current_page() {
        let (dir, page) = dir_with("<title>{{ site_title }}</title>\n{% include \"bar.html\" %}");
        let out = render(&page, dir.path(), &values(r#"Someone's <box> & "co""#, "/status")).expect("rendered");
        assert!(
            out.contains("<title>Someone&#39;s &lt;box&gt; &amp; &quot;co&quot;</title>"),
            "{out}"
        );
        assert!(
            out.contains(r#"<a href="/notes/">Notes</a>"#),
            "a slash unless both: {out}"
        );
        assert!(
            out.contains(r#"<a href="/status" aria-current="page">status</a>"#),
            "the name without a title: {out}"
        );
        assert!(!out.contains("<box>"), "nothing raw: {out}");
    }

    #[test]
    fn a_title_that_looks_like_a_template_is_text() {
        let (dir, page) = dir_with("{{ site_title }}");
        let out = render(&page, dir.path(), &values("{{ features }} {% raw %}", "")).expect("rendered");
        assert_eq!(out, "{{ features }} {% raw %}\n", "a value is never rendered again");
    }

    #[test]
    fn an_unknown_value_or_include_is_an_error() {
        let (dir, page) = dir_with("{{ nope }}");
        assert!(render(&page, dir.path(), &values("t", "")).is_err(), "unknown value");
        for name in [
            "../secret.html",
            "/etc/passwd",
            ".hidden.html",
            "missing.html",
            "sub/bar.html",
        ] {
            fs::write(&page, format!("{{% include \"{name}\" %}}")).expect("written");
            assert!(
                render(&page, dir.path(), &values("t", "")).is_err(),
                "{name} is not a partial"
            );
        }
    }

    #[test]
    fn the_inline_style_is_the_stylesheet_unescaped() {
        let (dir, page) = dir_with("{% if inline_style %}<style>{{ inline_style|safe }}</style>{% endif %}");
        let plain = render(&page, dir.path(), &values("t", "")).expect("rendered");
        assert_eq!(plain, "\n", "none but on the 403 page");
        let styled = values("t", "").with_inline_style("a[href=\"/\"] > b { }\n".to_owned());
        let out = render(&page, dir.path(), &styled).expect("rendered");
        assert_eq!(out, "<style>a[href=\"/\"] > b { }</style>\n", "CSS as it is");
    }

    #[test]
    fn render_to_replaces_the_page_whole() {
        let (dir, page) = dir_with("{{ site_title }}");
        let out = dir.path().join("out.html");
        fs::write(&out, "old").expect("written");
        render_to(&page, dir.path(), &values("new", ""), &out).expect("rendered");
        assert_eq!(fs::read_to_string(&out).expect("read"), "new\n", "replaced");
        fs::write(&page, "{{ broken").expect("written");
        assert!(
            render_to(&page, dir.path(), &values("x", ""), &out).is_err(),
            "a broken template"
        );
        assert_eq!(
            fs::read_to_string(&out).expect("read"),
            "new\n",
            "a failure leaves the old page"
        );
    }
}
