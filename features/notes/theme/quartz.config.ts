import { QuartzConfig } from "./quartz/cfg"
import * as Plugin from "./quartz/plugins"

// lookingglass theme for Quartz v4.5.2. Copied over the pinned checkout's quartz.config.ts by features/notes/build.sh.
// Build-time inputs arrive in the environment (this file is bundled by esbuild but run by Node, so process.env is
// live):
//   LG_NOTES_EXCLUDE   the EXCLUDE config key: space-separated paths relative to the vault ("digests/ .obsidian/ ...")
//   LG_NOTES_BASE_URL  "<host>/notes" with no scheme. Only the path part matters; see baseUrl below.

// "digests/" -> "digests": a path relative to the vault root. globby expands a directory to everything under it.
// Do not append "/**" here: globby then stats "<file>/**" for an excluded file and the build dies with ENOTDIR.
const ignorePatterns = (process.env.LG_NOTES_EXCLUDE ?? "digests/ .obsidian/ .trash/ templates/")
  .split(/\s+/)
  .map((p) => p.replace(/^\.?\/+/, "").replace(/\/+$/, ""))
  .filter((p) => p !== "" && p !== "." && !p.split("/").includes(".."))

const config: QuartzConfig = {
  configuration: {
    pageTitle: "Notes",
    pageTitleSuffix: "",
    enableSPA: true,
    enablePopovers: true,
    analytics: null,
    locale: "en-GB",
    // Every link Quartz writes is relative, so the host is never used for navigation. Only the path matters: 404.html
    // can be served at any depth, so Quartz roots its asset links at this path. The host is a placeholder
    // (.invalid never resolves); quartz.layout.ts strips the few <meta> tags that would print it.
    baseUrl: process.env.LG_NOTES_BASE_URL ?? "lookingglass.invalid/notes",
    ignorePatterns,
    defaultDateType: "modified",
    theme: {
      fontOrigin: "local",
      cdnCaching: false,
      typography: {
        // With fontOrigin "local" Quartz prints each name in quotes and appends its own system stack, so a name is
        // one family, never a comma list. See the header comment in custom.scss for the CSS this produces.
        header: "system-ui",
        body: "system-ui",
        code: "ui-monospace",
      },
      colors: {
        lightMode: {
          light: "#FFFFFF", // --lg-surface
          lightgray: "#DDE0E4", // --lg-rule
          gray: "#5F6670", // --lg-mute
          darkgray: "#16181D", // --lg-ink
          dark: "#16181D", // --lg-ink
          secondary: "#2456D6", // --lg-accent
          tertiary: "#16181D", // --lg-ink
          highlight: "rgba(36, 86, 214, 0.1)", // --lg-accent at 10%
          textHighlight: "#FBEBC8", // --lg-warn-tint
        },
        darkMode: {
          light: "#181B20",
          lightgray: "#2A2F37",
          gray: "#9AA1AB",
          darkgray: "#E8EAED",
          dark: "#E8EAED",
          secondary: "#8AB0FF",
          tertiary: "#E8EAED",
          highlight: "rgba(138, 176, 255, 0.1)",
          textHighlight: "#33290F",
        },
      },
    },
  },
  plugins: {
    transformers: [
      Plugin.FrontMatter(),
      // No "git": the build reads a staged copy of the vault that is not a git work tree. The stage copy keeps mtimes.
      Plugin.CreatedModifiedDate({
        priority: ["frontmatter", "filesystem"],
      }),
      Plugin.SyntaxHighlighting({
        theme: {
          light: "github-light",
          dark: "github-dark",
        },
        keepBackground: false,
      }),
      // mermaid: its script imports mermaid from cdnjs at run time. YouTube: an iframe to youtube.com.
      Plugin.ObsidianFlavoredMarkdown({
        enableInHtmlEmbed: false,
        mermaid: false,
        enableYouTubeEmbed: false,
      }),
      Plugin.GitHubFlavoredMarkdown(),
      Plugin.TableOfContents(),
      Plugin.CrawlLinks({ markdownLinkResolution: "shortest" }),
      Plugin.Description(),
      // "katex" adds a stylesheet and a script from cdn.jsdelivr.net to every page. "mathjax" renders SVG at build
      // time.
      Plugin.Latex({ renderEngine: "mathjax" }),
    ],
    filters: [Plugin.RemoveDrafts()],
    emitters: [
      Plugin.AliasRedirects(),
      Plugin.ComponentResources(),
      Plugin.ContentPage(),
      Plugin.FolderPage(),
      Plugin.TagPage(),
      // The sitemap and the RSS feed print absolute URLs, and the host is not known at build time.
      Plugin.ContentIndex({
        enableSiteMap: false,
        enableRSS: false,
      }),
      Plugin.Assets(),
      Plugin.Static(),
      Plugin.Favicon(),
      Plugin.NotFoundPage(),
      // No CustomOgImages: it prints absolute URLs and downloads fonts from Google at build time.
    ],
  },
}

export default config
