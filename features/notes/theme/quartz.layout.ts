import { h } from "preact"
import { PageLayout, SharedLayout } from "./quartz/cfg"
import * as Component from "./quartz/components"
import { QuartzComponent, QuartzComponentProps } from "./quartz/components/types"
import { FullSlug, resolveRelative } from "./quartz/util/path"

// lookingglass layout for Quartz v4.5.2: the portal's bar on top of every page, a home page that is never empty,
// no graph, no dark-mode toggle, no reader mode, and nothing that names another host. Quartz v4.5.2 has no option
// for the last part, so the built-in Head is wrapped below and the offending elements are dropped from what it
// renders. ../check-output.mjs fails the build on a regression.

type Node = any

// Rebuilds a rendered preact tree without the elements `drop` matches.
function prune(node: Node, drop: (n: Node) => boolean): Node {
  if (Array.isArray(node)) {
    return node.map((n) => prune(n, drop)).filter((n) => n !== null)
  }
  if (node === null || typeof node !== "object" || !("props" in node)) {
    return node
  }
  if (drop(node)) {
    return null
  }
  if (node.props && node.props.children !== undefined) {
    node.props.children = prune(node.props.children, drop)
  }
  return node
}

function wrap(inner: QuartzComponent, drop: (n: Node) => boolean): QuartzComponent {
  const Wrapped: QuartzComponent = (props) => prune(inner(props), drop)
  Wrapped.css = inner.css
  Wrapped.beforeDOMLoaded = inner.beforeDOMLoaded
  Wrapped.afterDOMLoaded = inner.afterDOMLoaded
  return Wrapped
}

// Head: drop the unconditional <link rel="preconnect" href="https://cdnjs.cloudflare.com"> and the social-card
// <meta> tags that print an absolute URL built from baseUrl, whose host is a placeholder. og:image:alt goes with
// the image it described.
const absoluteMeta =
  /^(og:image|og:image:url|og:image:type|og:image:alt|og:url|twitter:image|twitter:url|twitter:domain)$/
const Head = wrap(
  Component.Head(),
  (n) =>
    (n.type === "link" && n.props.rel === "preconnect") ||
    (n.type === "meta" && absoluteMeta.test(n.props.property ?? n.props.name ?? "")),
)

// --- the portal bar ---------------------------------------------------------------------------------------------
// The same bar as on / and /status (lib/site.sh writes that one): the site title linking home and one link per
// feature, the notes link marked current. build.sh passes the inputs in the environment:
//   SITE_TITLE     the config key
//   LG_NOTES_BAR   JSON, [{ "href": "/notes/", "title": "Notes", "current": true }, ...] in feature order
// Both are text from the config and the manifests. They only ever reach the page as preact text and attribute
// values, which preact escapes. custom.scss repeats the .lg-bar rules of site/assets/lg.css.
type BarLink = { href: string; title: string; current: boolean }

function barLinks(): BarLink[] {
  let raw: unknown = []
  try {
    raw = JSON.parse(process.env.LG_NOTES_BAR || "[]")
  } catch {
    raw = []
  }
  const links: BarLink[] = []
  for (const l of Array.isArray(raw) ? raw : []) {
    // A link in the bar is a path on this host, never another one.
    if (l && typeof l.href === "string" && typeof l.title === "string" && /^\/(?!\/)/.test(l.href)) {
      links.push({ href: l.href, title: l.title, current: l.current === true })
    }
  }
  // Built outside ./lookingglass (no feature list): the bar still says where the visitor is.
  return links.length > 0 ? links : [{ href: "/notes/", title: "Notes", current: true }]
}

const siteTitle = process.env.SITE_TITLE || "lookingglass"
const links = barLinks()

// data-router-ignore: without it Quartz's SPA router would fetch "/" and morph it into the notes page. With it the
// browser does a full page load.
const Bar: QuartzComponent = () =>
  h(
    "div",
    { class: "lg-bar" },
    h(
      "div",
      { class: "lg-wrap" },
      h("a", { class: "lg-title", href: "/", "data-router-ignore": true }, siteTitle),
      h(
        "nav",
        { "aria-label": "Features" },
        links.map((l) =>
          h("a", { href: l.href, "aria-current": l.current ? "page" : undefined, "data-router-ignore": true }, l.title),
        ),
      ),
    ),
  )

// A note opened in a new tab: Quartz's explorer finds no saved scroll position and calls scrollIntoView on the
// current note's entry, which also scrolls the window and takes the bar off the screen. With a position saved
// Quartz restores that instead, so one is saved before its script runs, and the entry is brought into view here by
// scrolling the explorer's own list and nothing else. The script goes into prescript.js.
Bar.beforeDOMLoaded = `
if (sessionStorage.getItem("explorerScrollTop") === null) {
  sessionStorage.setItem("explorerScrollTop", "0")
  let tries = 0
  const reveal = () => {
    const list = document.querySelector(".explorer-ul")
    const active = list && list.querySelector(".active")
    if (active) {
      const box = list.getBoundingClientRect()
      const row = active.getBoundingClientRect()
      if (row.top < box.top || row.bottom > box.bottom) {
        list.scrollTop += row.top - box.top - box.height / 2
      }
    } else if (++tries < 120) {
      requestAnimationFrame(reveal)
    }
  }
  document.addEventListener("nav", reveal, { once: true })
}
`

// The bar carries the way back to the portal, so there is no footer. The slot must still hold a component.
const NoFooter: QuartzComponent = () => null

// --- the home page --------------------------------------------------------------------------------------------------
// A vault with no index.md of its own gets a stub from build.sh (front matter only, marked lg-home: generated).
// On that page the vault's top-level folders are listed, each linking to its folder page. They are read from the
// notes Quartz parsed, so a folder that is excluded, hidden or holds no note cannot appear.
const isHome = (page: QuartzComponentProps) => page.fileData.slug === "index"
const isGeneratedHome = (page: QuartzComponentProps) =>
  isHome(page) && page.fileData.frontmatter?.["lg-home"] === "generated"

// Quartz builds no page for a note under a top-level folder called "tags": that path belongs to its tag pages
// (emitters/contentPage.tsx). Such a note is in allFiles all the same, so the home page lists must leave it out
// or they would link to pages that do not exist.
const hasPage = (slug: string | undefined) => slug !== undefined && slug !== "index" && !slug.startsWith("tags/")

const HomeFolders: QuartzComponent = ({ allFiles, fileData }: QuartzComponentProps) => {
  // Keyed by the folder's name in the vault, so two folders Quartz gives the same slug each keep their own row.
  const folders = new Map<string, { slug: string; count: number }>()
  for (const file of allFiles) {
    const slug = (file.slug ?? "").split("/")
    const path = (file.relativePath ?? "").split("/")
    if (slug.length < 2 || path.length < 2 || !hasPage(file.slug)) {
      continue
    }
    const folder = folders.get(path[0]) ?? { slug: slug[0], count: 0 }
    folder.count += 1
    folders.set(path[0], folder)
  }
  if (folders.size === 0) {
    return null
  }
  const sorted = [...folders.entries()].sort((a, b) =>
    a[0].localeCompare(b[0], "en", { numeric: true, sensitivity: "base" }),
  )
  return h(
    "section",
    { class: "lg-home" },
    h("h2", null, "Folders"),
    h(
      "ul",
      null,
      sorted.map(([name, folder]) =>
        h(
          "li",
          null,
          h(
            "a",
            { href: resolveRelative(fileData.slug!, `${folder.slug}/index` as FullSlug) },
            h("span", { class: "n" }, name),
            h("span", { class: "m" }, folder.count === 1 ? "1 note" : `${folder.count} notes`),
          ),
        ),
      ),
    ),
  )
}

// The generated home page starts at its lists, as /status starts at its first panel: the bar already says
// "Notes". The heading is still there for a screen reader and for the document outline.
const HomeTitle: QuartzComponent = () => h("h1", { class: "lg-sr" }, "Notes")

// The ten notes changed last, on the home page only (under the vault's own index.md when it has one). Quartz
// prints the heading and an empty list when there is no note to show, so the component is left out then.
const RecentNotes = Component.RecentNotes({
  title: "Recently changed",
  limit: 10,
  showTags: false,
  filter: (file) => hasPage(file.slug),
})
const hasRecent = (page: QuartzComponentProps) => isHome(page) && page.allFiles.some((file) => hasPage(file.slug))

// The trail stops at the folder: the title under it is the current page.
const Breadcrumbs = Component.Breadcrumbs({ showCurrentPage: false })

// components shared across all pages
export const sharedPageComponents: SharedLayout = {
  head: Head,
  header: [Bar],
  afterBody: [
    Component.ConditionalRender({ component: HomeFolders, condition: isGeneratedHome }),
    Component.ConditionalRender({ component: RecentNotes, condition: hasRecent }),
  ],
  footer: NoFooter,
}

// components for pages that display a single page (e.g. a single note)
export const defaultContentPageLayout: PageLayout = {
  beforeBody: [
    Component.ConditionalRender({ component: Breadcrumbs, condition: (page) => !isHome(page) }),
    Component.ConditionalRender({ component: Component.ArticleTitle(), condition: (page) => !isGeneratedHome(page) }),
    Component.ConditionalRender({ component: HomeTitle, condition: isGeneratedHome }),
    // The stub has no text to date or to time.
    Component.ConditionalRender({ component: Component.ContentMeta(), condition: (page) => !isGeneratedHome(page) }),
    Component.TagList(),
  ],
  // No PageTitle: the bar already says "Notes", and links to the notes home.
  left: [Component.Search(), Component.Explorer()],
  right: [Component.DesktopOnly(Component.TableOfContents()), Component.Backlinks()],
}

// components for pages that display lists of pages  (e.g. tags or folders)
export const defaultListPageLayout: PageLayout = {
  beforeBody: [Breadcrumbs, Component.ArticleTitle(), Component.ContentMeta()],
  left: [Component.Search(), Component.Explorer()],
  right: [],
}
