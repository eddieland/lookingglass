//! The portal's own pages: the landing page and the error pages, rendered from `site/templates` and the features
//! into `<state>/site`. A port of `lib/site.sh`, byte for byte (tests/site.rs compares the two).
//!
//! The values are spliced in one left-to-right pass over each line, the earliest token first: a value is never
//! scanned again, so a title holding `&`, `\`, `|`, `/` or a token's own name comes out as it went in.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::feature::{Feature, Slash};

/// The files a site build puts in place, in the order the shell moves them.
const OUTPUTS: &[&str] = &[
    "assets/lg.css",
    "assets/status.js",
    "assets/icon.png",
    "errors/403.html",
    "errors/404.html",
    "errors/503.html",
    "index.html",
];

/// The five characters HTML cares about, escaped. Every user text that reaches a page goes through here.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Where a feature's links point: the route for `SLASH=both`, the route and a slash otherwise.
fn href(feature: &Feature) -> String {
    match feature.slash {
        Slash::Both => feature.route.clone(),
        Slash::Redirect => format!("{}/", feature.route),
    }
}

fn title(feature: &Feature) -> String {
    escape(if feature.title.is_empty() {
        &feature.name
    } else {
        &feature.title
    })
}

/// The bar: the site title linking home, and one link per feature, the one at `current` marked.
fn bar(site_title: &str, features: &[Feature], current: &str) -> String {
    let mut out = String::from("<header class=\"lg-bar\">\n      <div class=\"lg-wrap\">\n");
    let _ = writeln!(
        out,
        "        <a class=\"lg-title\" href=\"/\">{}</a>",
        escape(site_title)
    );
    out.push_str("        <nav aria-label=\"Features\">\n");
    for feature in features {
        let marked = if feature.route == current {
            " aria-current=\"page\""
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "          <a href=\"{}\"{marked}>{}</a>",
            escape(&href(feature)),
            title(feature)
        );
    }
    out.push_str("        </nav>\n      </div>\n    </header>");
    out
}

/// One card per feature: the whole card is the link, and status.js adds the badge and the facts.
fn cards(features: &[Feature]) -> String {
    features
        .iter()
        .map(|feature| {
            format!(
                concat!(
                    "<a class=\"lg-card\" data-feature=\"{}\" href=\"{}\">",
                    "<span class=\"n\">{}</span><span class=\"s\">{}</span><span class=\"f\"></span></a>",
                ),
                escape(&feature.name),
                escape(&href(feature)),
                title(feature),
                escape(&feature.summary)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The lines of a text as awk reads its records: split on `\n` alone, with no empty record after a final one.
fn records(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n')
        .map(|line| line.strip_suffix('\n').unwrap_or(line))
}

/// What a template's tokens become.
#[derive(Debug, Clone)]
pub struct Values {
    tokens: Vec<(&'static str, String)>,
}

impl Values {
    /// The values for a page at `current` (the landing page is `/`, an error page nothing).
    pub fn new(config: &Config, features: &[Feature], current: &str) -> Self {
        let site_title = config
            .get("SITE_TITLE")
            .filter(|t| !t.is_empty())
            .unwrap_or("lookingglass");
        let interval = config
            .get("STATUS_INTERVAL")
            .filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or("60");
        Self {
            tokens: vec![
                ("@LG_BAR@", bar(site_title, features, current)),
                ("@LG_SITE_TITLE@", escape(site_title)),
                ("@LG_STATUS_INTERVAL@", interval.to_owned()),
                ("@LG_CARDS@", cards(features)),
            ],
        }
    }

    /// Adds `@LG_INLINE_STYLE@`: the stylesheet inside a `<style>` element, for the 403 page, which a denied
    /// visitor sees without the stylesheet.
    #[must_use]
    pub fn with_inline_style(mut self, css: &str) -> Self {
        let mut style = String::from("<style>");
        for line in records(css) {
            style.push('\n');
            style.push_str(line);
        }
        style.push_str("\n    </style>");
        self.tokens.push(("@LG_INLINE_STYLE@", style));
        self
    }

    /// Fills in one template: every line ends with a newline, as awk prints it.
    pub fn render(&self, template: &str) -> String {
        let mut out = String::with_capacity(template.len() * 2);
        for line in records(template) {
            let mut rest = line;
            loop {
                let earliest = self
                    .tokens
                    .iter()
                    .filter_map(|(token, value)| rest.find(token).map(|at| (at, *token, value)))
                    .min_by_key(|(at, _, _)| *at);
                let Some((at, token, value)) = earliest else {
                    break;
                };
                out.push_str(rest.get(..at).unwrap_or_default());
                out.push_str(value);
                rest = rest.get(at + token.len()..).unwrap_or_default();
            }
            out.push_str(rest);
            out.push('\n');
        }
        out
    }
}

/// Renders the portal's pages from `root/site` into `state/site`. Everything is written into a scratch directory
/// first, then each file is renamed into place, so no page is ever half-written or missing.
///
/// # Errors
///
/// When a template or asset cannot be read or a page cannot be put in place; the pages already there stay.
pub fn build(root: &Path, state: &Path, config: &Config, features: &[Feature]) -> io::Result<()> {
    let source = root.join("site");
    let out = state.join("site");
    let scratch = state.join(format!("site.tmp.{}", std::process::id()));
    let _ignored = fs::remove_dir_all(&scratch);
    let result = render_into(&source, &scratch, &out, config, features);
    let _ignored = fs::remove_dir_all(&scratch);
    result
}

fn render_into(source: &Path, scratch: &Path, out: &Path, config: &Config, features: &[Feature]) -> io::Result<()> {
    for dir in [
        scratch.join("assets"),
        scratch.join("errors"),
        out.join("assets"),
        out.join("errors"),
    ] {
        fs::create_dir_all(dir)?;
    }
    for asset in ["lg.css", "status.js", "icon.png"] {
        fs::copy(source.join("assets").join(asset), scratch.join("assets").join(asset))?;
    }
    let template = |name: &str| fs::read_to_string(source.join("templates").join(name));
    let page = Values::new(config, features, "");
    fs::write(
        scratch.join("index.html"),
        Values::new(config, features, "/").render(&template("index.html")?),
    )?;
    fs::write(scratch.join("errors/404.html"), page.render(&template("404.html")?))?;
    fs::write(scratch.join("errors/503.html"), page.render(&template("503.html")?))?;
    let css = fs::read_to_string(source.join("assets/lg.css"))?;
    fs::write(
        scratch.join("errors/403.html"),
        page.with_inline_style(&css).render(&template("403.html")?),
    )?;
    for file in OUTPUTS {
        let from: PathBuf = scratch.join(file);
        if fs::metadata(&from)?.len() == 0 {
            return Err(io::Error::other(format!("{file} came out empty")));
        }
        fs::rename(from, out.join(file))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(tokens: &[(&'static str, &str)]) -> Values {
        Values {
            tokens: tokens.iter().map(|(t, v)| (*t, (*v).to_owned())).collect(),
        }
    }

    #[test]
    fn a_value_is_never_scanned_again() {
        let v = values(&[("@A@", "@B@ & \\1 | /"), ("@B@", "b")]);
        assert_eq!(
            v.render("x @A@ y @B@\n"),
            "x @B@ & \\1 | / y b\n",
            "the value of A keeps B's name"
        );
        assert_eq!(
            v.render("@B@@A@"),
            "b@B@ & \\1 | /\n",
            "the earliest first, and a newline added"
        );
        assert_eq!(v.render("none\n\nhere"), "none\n\nhere\n", "lines without a token");
    }

    #[test]
    fn escape_covers_the_five() {
        assert_eq!(
            escape("<a href=\"x\">'&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;",
            "all five"
        );
    }

    #[test]
    fn inline_style_wraps_every_line() {
        let v = values(&[]).with_inline_style("a{}\nb{}\n");
        assert_eq!(
            v.render("@LG_INLINE_STYLE@"),
            "<style>\na{}\nb{}\n    </style>\n",
            "the stylesheet inline"
        );
    }
}
