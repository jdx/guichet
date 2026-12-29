// Look for broken links and anchors in the built site. VitePress itself only looks at
// links between Markdown files, and not at their anchors.
import { existsSync, globSync, readFileSync } from "node:fs";

const dist = new URL("dist/", import.meta.url).pathname;
const site = "https://guichet.jdx.dev";
const files = globSync("**/*.html", { cwd: dist });
const pages = new Map(files.map((file) => [file, readFileSync(dist + file, "utf8")]));
const text = (attribute) =>
  attribute.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, "&");
const ids = new Map(
  [...pages].map(([file, html]) => [
    file,
    new Set([...html.matchAll(/\sid="([^"]+)"/g)].map(([, id]) => text(id))),
  ]),
);

const broken = [];
let count = 0;
for (const [file, html] of pages) {
  const page = `/${file.replace(/(^|\/)index\.html$/, "$1").replace(/\.html$/, "")}`;
  for (const [, href] of html.matchAll(/<a\s[^>]*?href="([^"]*)"/g)) {
    const url = new URL(text(href), site + page);
    if (url.origin !== site) continue;
    count++;
    const path = decodeURIComponent(url.pathname.slice(1));
    const target = [path, `${path}.html`, `${path}index.html`].find(
      (name) => name && !name.endsWith("/") && existsSync(dist + name),
    );
    const id = decodeURIComponent(url.hash.slice(1));
    if (!target || (id && !ids.get(target)?.has(id))) broken.push(`${page}: ${text(href)}`);
  }
}

if (!count) broken.push("There are no links at all, so something is wrong with this check.");
if (broken.length) {
  console.error(`Broken links:\n${broken.join("\n")}`);
  process.exit(1);
}
console.log(`${count} links on ${files.length} pages work.`);
