// A classic browser worker, bundled with Prism by build.sh. Return offsets
// into the original patch lines. Never send HTML or rewrite the diff text.
const languages = {
  rs: "rust", js: "javascript", mjs: "javascript", cjs: "javascript", jsx: "jsx",
  ts: "typescript", mts: "typescript", cts: "typescript", tsx: "tsx",
  html: "markup", xml: "markup", svg: "markup", vue: "markup", css: "css", scss: "scss",
  py: "python", pyi: "python", rb: "ruby", go: "go", c: "c", h: "c", cpp: "cpp",
  hpp: "cpp", cc: "cpp", cxx: "cpp", cs: "csharp", java: "java", kt: "kotlin",
  kts: "kotlin", scala: "scala", swift: "swift", php: "php", lua: "lua", pl: "perl",
  sh: "bash", bash: "bash", zsh: "bash", ps1: "powershell", sql: "sql", graphql: "graphql",
  json: "json", jsonc: "json", yaml: "yaml", yml: "yaml", toml: "toml", ini: "ini",
  dockerfile: "docker", makefile: "makefile", md: "markdown", markdown: "markdown",
  dart: "dart", zig: "zig", ex: "elixir", exs: "elixir", tf: "hcl", hcl: "hcl", nix: "nix",
};

function grammar(path) {
  const name = path.split("/").pop().toLowerCase();
  const ext = name.slice(name.lastIndexOf(".") + 1);
  return Object.hasOwn(languages, ext) ? languages[ext] : null;
}

// Tokenize one side of one hunk at a time. Context belongs to both sides
// for parsing, and takes its colors from the new side when displayed.
function color(lines, indexes, syntax, old, ranges) {
  if (!syntax || !indexes.length) return;
  let code = indexes.map((i) => lines[i].slice(1)).join("\n");
  // A closing tag first suggests the hunk starts inside PHP. Give Prism
  // the missing opener on a line of its own and skip that synthetic row.
  const insidePhp = syntax === "php" && code.match(/<\?|\?>/)?.[0] === "?>";
  if (insidePhp) code = "<?php\n" + code;
  let row = insidePhp ? -1 : 0;
  let column = 1; // leave the diff marker alone
  function visit(tokens, type) {
    if (Array.isArray(tokens)) {
      for (const token of tokens) visit(token, type);
    } else if (typeof tokens === "string") {
      const parts = tokens.split("\n");
      for (const [i, part] of parts.entries()) {
        if (i) {
          row++;
          column = 1;
        }
        const index = indexes[row];
        if (index !== undefined && part && type && (!old || lines[index].startsWith("-"))) {
          ranges.push([index, column, column + part.length, type]);
        }
        column += part.length;
      }
    } else {
      visit(tokens.content, tokens.type);
    }
  }
  // PHP separates markup before tokenization. JSX and TSX restore prose after it.
  const env = { code, language: syntax, grammar: Prism.languages[syntax] };
  Prism.hooks.run("before-tokenize", env);
  env.tokens = Prism.tokenize(env.code, env.grammar);
  Prism.hooks.run("after-tokenize", env);
  visit(env.tokens);
}

self.onmessage = ({ data: { filename, previous, patch } }) => {
  const lines = patch.split("\n");
  const before = grammar(previous || filename);
  const after = grammar(filename);
  const ranges = [];
  const removed = [];
  const added = [];
  function finish() {
    if (removed.some((i) => lines[i].startsWith("-"))) color(lines, removed, before, true, ranges);
    color(lines, added, after, false, ranges);
    removed.length = added.length = 0;
  }
  for (const [i, line] of lines.entries()) {
    if (line.startsWith("@@")) finish();
    if (line.startsWith(" ") || line.startsWith("-")) removed.push(i);
    if (line.startsWith(" ") || line.startsWith("+")) added.push(i);
  }
  finish();
  self.postMessage(ranges);
};
