import { readdirSync } from "node:fs";
import { defineConfig } from "vitepress";

const site = "https://guichet.jdx.dev";
const code = "https://github.com/jdx/guichet";

// `mise run render` writes one page for each command.
const commands = readdirSync(new URL("../cli", import.meta.url))
  .filter((file) => file !== "index.md")
  .map((file) => file.replace(/\.md$/, ""))
  .sort()
  .map((name) => ({ text: name, link: `/cli/${name}` }));

/** The anchor that GitHub gives a heading. */
function githubAnchor(heading) {
  return heading
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\p{M}_ -]/gu, "")
    .replaceAll(" ", "-");
}

export default defineConfig({
  title: "guichet",
  description:
    "guichet saves every GitHub notification you get, shows who is waiting for you, and says so when it can't be sure that it has everything.",
  lang: "en",
  cleanUrls: true,
  // GitHub shows a README below the files of its folder.
  rewrites: { "approvals/README.md": "approvals/index.md" },
  sitemap: { hostname: site },
  head: [["link", { rel: "icon", type: "image/svg+xml", href: "/favicon.svg" }]],

  markdown: {
    // Code has one color, like the rest of the site.
    theme: { light: "none", dark: "none" },
    // The same links work here and on GitHub.
    anchor: { slugify: githubAnchor },
    config(md) {
      md.core.ruler.push("readme", ({ tokens }) => {
        for (const link of tokens.flatMap(({ children }) => children ?? [])) {
          const href = link.type === "link_open" && link.attrGet("href");
          if (href && !href.includes(":")) {
            link.attrSet("href", href.replace(/(^|\/)README\.md(?=#|$)/, "$1index.md"));
          }
        }
      });
    },
  },

  themeConfig: {
    logo: { light: "/logo-light.svg", dark: "/logo-dark.svg", alt: "" },
    // Shown on every page.
    notice: {
      title: "This is a personal project. It isn't meant for others to use yet.",
      text: "Nothing is released, and anything may change or break without notice.",
    },
    nav: [
      { text: "GitHub", link: code },
      // Its site doesn't exist yet.
      { text: "entrepot", link: "https://github.com/jdx/entrepot" },
    ],
    sidebar: [
      { text: "Start", items: [{ text: "Set it up", link: "/start" }] },
      {
        text: "Use it",
        items: [
          { text: "The page", link: "/page" },
          { text: "Builds", link: "/builds" },
          { text: "Provider approvals", link: "/provider-approvals" },
          { text: "Working on something", link: "/working" },
          { text: "Reading a pull request", link: "/pull-requests" },
          { text: "Reading an issue", link: "/issues" },
          { text: "Approving pull requests", link: "/approvals/" },
          { text: "Approvals on Cloudflare", link: "/approvals/cloudflare" },
          { text: "Is anything missing?", link: "/status" },
        ],
      },
      {
        text: "How it works",
        items: [
          { text: "Catching notifications", link: "/design-catching" },
          { text: "Work items", link: "/design-work-items" },
        ],
      },
      {
        text: "Reference",
        items: [{ text: "Commands", link: "/cli/", collapsed: true, items: commands }],
      },
    ],
    outline: { level: [2, 3], label: "On this page" },
    docFooter: { prev: "Previous", next: "Next" },
    footer: { message: 'MIT License · <a href="https://jdx.dev">jdx.dev</a>' },
    search: {
      provider: "local",
      options: {
        translations: { modal: { noResultsText: "Nothing about" } },
      },
    },
  },

  transformPageData(page) {
    // Its heading is only the name of the command.
    if (page.relativePath === "cli/index.md") return { title: "Commands" };
  },

  transformHead({ pageData, title, description }) {
    if (pageData.isNotFound) return [];
    const path = pageData.relativePath.replace(/(^|\/)index\.md$/, "$1").replace(/\.md$/, "");
    const url = `${site}/${path}`;
    return [
      ["link", { rel: "canonical", href: url }],
      ["meta", { property: "og:url", content: url }],
      ["meta", { property: "og:site_name", content: "guichet" }],
      ["meta", { property: "og:title", content: title }],
      ["meta", { property: "og:description", content: description }],
    ];
  },
});
