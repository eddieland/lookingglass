import { PageLayout, SharedLayout } from "./quartz/cfg"
import * as Component from "./quartz/components"
import { QuartzComponent } from "./quartz/components/types"

// lookingglass layout for Quartz v4.5.2: no graph, no dark-mode toggle, no reader mode, and nothing that names
// another host. Quartz v4.5.2 has no option for the last part, so two built-in components are wrapped below and the
// offending elements are dropped from what they render. ../check-output.mjs fails the build on a regression.

type Node = any

// Rebuilds a rendered preact tree without the elements `drop` matches, after applying `edit` to the ones kept.
function prune(node: Node, drop: (n: Node) => boolean, edit: (n: Node) => void = () => {}): Node {
  if (Array.isArray(node)) {
    return node.map((n) => prune(n, drop, edit)).filter((n) => n !== null)
  }
  if (node === null || typeof node !== "object" || !("props" in node)) {
    return node
  }
  if (drop(node)) {
    return null
  }
  edit(node)
  if (node.props && node.props.children !== undefined) {
    node.props.children = prune(node.props.children, drop, edit)
  }
  return node
}

function wrap(
  inner: QuartzComponent,
  drop: (n: Node) => boolean,
  edit?: (n: Node) => void,
): QuartzComponent {
  const Wrapped: QuartzComponent = (props) => prune(inner(props), drop, edit)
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

// Footer: drop the "Created with Quartz" line (it links to quartz.jzhao.xyz), and mark the portal links so Quartz's
// SPA router leaves them alone. Without data-router-ignore it would fetch "/" and morph it into the notes page.
const Footer = wrap(
  Component.Footer({
    links: {
      lookingglass: "/",
      Status: "/status",
    },
  }),
  (n) => n.type === "p",
  (n) => {
    if (n.type === "a") {
      n.props["data-router-ignore"] = true
    }
  },
)

// components shared across all pages
export const sharedPageComponents: SharedLayout = {
  head: Head,
  header: [],
  afterBody: [],
  footer: Footer,
}

// components for pages that display a single page (e.g. a single note)
export const defaultContentPageLayout: PageLayout = {
  beforeBody: [
    Component.ConditionalRender({
      component: Component.Breadcrumbs(),
      condition: (page) => page.fileData.slug !== "index",
    }),
    Component.ArticleTitle(),
    Component.ContentMeta(),
    Component.TagList(),
  ],
  left: [
    Component.PageTitle(),
    Component.MobileOnly(Component.Spacer()),
    Component.Search(),
    Component.Explorer(),
  ],
  right: [Component.DesktopOnly(Component.TableOfContents()), Component.Backlinks()],
}

// components for pages that display lists of pages  (e.g. tags or folders)
export const defaultListPageLayout: PageLayout = {
  beforeBody: [Component.Breadcrumbs(), Component.ArticleTitle(), Component.ContentMeta()],
  left: [
    Component.PageTitle(),
    Component.MobileOnly(Component.Spacer()),
    Component.Search(),
    Component.Explorer(),
  ],
  right: [],
}
