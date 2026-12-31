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
  let row = 0;
  if (syntax === "php") {
    // A patch can omit both the opening PHP tag and any later reopening.
    // Look for a PHP statement before the first close, since a literal ?>
    // can also occur in markup or a continued comment.
    const open = code.indexOf("<?");
    const close = code.indexOf("?>");
    const markup = /^\s*<[a-z!/]/i.test(code);
    if (open < 0 && markup) syntax = "markup";
    if (!markup && close >= 0 && (open < 0 || close < open)) {
      const prefix = code.slice(0, close).trim();
      const first = Prism.tokenize(prefix, Prism.languages.php)[0];
      if (!prefix || /[;{}:]$/.test(prefix) || ["keyword", "variable", "function"].includes(first?.type)) {
        code = "<?php\n" + code;
        row = -1; // skip the synthetic line when mapping token offsets
      }
    }
  }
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
