// usage: node check-output.mjs <outdir>
// Fails (exit 1) when anything Quartz or the theme emitted names another host. build.sh runs it on every build, so
// a Quartz or theme change that brings back a CDN link is never published.
//
// What is checked is the site's own frame: the stylesheet and the two scripts at the root, and on every page
// everything outside the <article> element. What a note says or embeds is not: a note may link anywhere, and an
// image or frame it embeds from another host is blocked in the browser by the Content-Security-Policy.
import fs from "node:fs"
import path from "node:path"

const out = process.argv[2]
if (!out || !fs.statSync(out, { throwIfNoEntry: false })?.isDirectory()) {
  console.error("usage: node check-output.mjs <outdir>")
  process.exit(2)
}

// SVG and MathML namespace strings. They are names, never fetched.
const allowedHosts = new Set(["www.w3.org"])
// baseUrl's host in quartz.config.ts. Quartz prints it in a few <meta> tags unless quartz.layout.ts strips them.
const placeholder = "lookingglass.invalid"

const findings = []
const report = (file, what) => findings.push(`${path.relative(out, file) || file}: ${what}`)

const schemeUrl = /\b(?:https?|wss?|ftp):\/\/([a-z0-9.-]+)/gi
const externalValue = /^\s*(?:(?:https?|wss?|ftp):)?\/\//i
// The same names as absoluteMeta in theme/quartz.layout.ts, minus the ones that carry text, not a URL.
const socialMeta =
  /\b(?:property|name)\s*=\s*["']?(?:og:image|og:image:url|og:url|twitter:image|twitter:url|twitter:domain)["'\s]/i
const urlAttr =
  /\b(href|src|srcset|poster|action|formaction|data|manifest|ping)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi

// Every absolute URL in a stylesheet or a script, whatever it is used for.
function checkText(file, text, where) {
  for (const m of text.matchAll(schemeUrl)) {
    if (!allowedHosts.has(m[1].toLowerCase())) report(file, `${where} names ${m[0]}`)
  }
  if (text.includes(placeholder)) report(file, `${where} names ${placeholder}`)
}

function checkStylesheet(file, text) {
  checkText(file, text, "the stylesheet")
  if (/url\(\s*["']?\/\//i.test(text)) report(file, "the stylesheet has a protocol-relative url()")
  if (/@import\s+(?:url\(\s*)?["']?(?:[a-z]+:)?\/\//i.test(text)) report(file, "the stylesheet imports another host")
}

function checkPage(file, html) {
  // The note itself runs from the first <article to the last </article> (transcluded notes nest inside it).
  const start = html.search(/<article[\s>]/i)
  const end = html.toLowerCase().lastIndexOf("</article>")
  const frame = start >= 0 && end > start ? html.slice(0, start) + html.slice(end) : html

  for (const tag of frame.matchAll(/<([a-z][a-z0-9-]*)\b([^>]*)>/gi)) {
    const [, name, attrs] = tag
    for (const a of attrs.matchAll(urlAttr)) {
      const value = a[2] ?? a[3] ?? a[4] ?? ""
      const external = a[1].toLowerCase() === "srcset" ? /(?:^|[\s,])(?:[a-z]+:)?\/\//i : externalValue
      if (external.test(value)) report(file, `<${name} ${a[1]}="${value}">`)
    }
    // Social-card tags whose value is an absolute URL. Exact names only (the ones quartz.layout.ts drops):
    // og:image:alt carries the note's description, which may well start with "//" or a scheme.
    if (name.toLowerCase() === "meta" && socialMeta.test(attrs + " ")) {
      const content = /\bcontent\s*=\s*(?:"([^"]*)"|'([^']*)')/i.exec(attrs)
      if (content && externalValue.test(content[1] ?? content[2])) report(file, `<meta ${attrs.trim()}>`)
    }
  }
  for (const block of frame.matchAll(/<(script|style)\b[^>]*>([\s\S]*?)<\/\1>/gi)) {
    checkText(file, block[2], `an inline <${block[1].toLowerCase()}>`)
  }
  if (frame.includes(placeholder)) report(file, `the page names ${placeholder}`)
}

function walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name)
    if (entry.isDirectory()) {
      walk(file)
    } else if (entry.isFile() && entry.name.endsWith(".html")) {
      const html = fs.readFileSync(file, "utf8")
      // Only pages Quartz rendered. An .html file kept in the vault is copied through as an attachment.
      if (html.includes('id="quartz-root"')) checkPage(file, html)
    }
  }
}

for (const name of ["index.css", "prescript.js", "postscript.js"]) {
  const file = path.join(out, name)
  if (!fs.existsSync(file)) {
    report(file, "missing")
  } else if (name.endsWith(".css")) {
    checkStylesheet(file, fs.readFileSync(file, "utf8"))
  } else {
    checkText(file, fs.readFileSync(file, "utf8"), "the script")
  }
}
walk(out)

if (findings.length > 0) {
  console.error(`notes: ${findings.length} reference(s) to another host in the build:`)
  for (const f of findings.slice(0, 20)) console.error(`  ${f}`)
  if (findings.length > 20) console.error(`  ... and ${findings.length - 20} more`)
  process.exit(1)
}
