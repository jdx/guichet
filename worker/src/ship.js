import MarkdownIt from "markdown-it";
import { spaResponse } from "./page.js";

// Keep the report's headings below Ship's own navigation and never load remote media.
const markdown = new MarkdownIt({ html: false }).disable("image");
markdown.renderer.rules.heading_open = () => "<h4>";
markdown.renderer.rules.heading_close = () => "</h4>\n";
markdown.validateLink = (url) => /^https?:\/\//i.test(url);
markdown.renderer.rules.link_open = (tokens, index, options, env, renderer) => {
  tokens[index].attrSet("rel", "noreferrer");
  return renderer.renderToken(tokens, index, options);
};

function renderProse(value, useMarkdown) {
  if (useMarkdown) {
    const env = {};
    const tokens = markdown.parse(value, env);
    // At the nesting limit markdown-it can silently discard later paragraphs.
    if (tokens.every((token) => token.level < markdown.options.maxNesting - 1)) {
      return { html: markdown.renderer.render(tokens, markdown.options, env), plain: null };
    }
  }
  return { html: null, plain: String(value) };
}

function formatReport(saved, head, base) {
  if (!saved) return null;
  const stale = saved.head !== head || saved.base !== base;
  const useMarkdown = Boolean(saved.report.markdown);
  const fields = [
    ["overview", "Overview"],
    ["decision", "Decision needed"],
    ["behavior", "Behavior changes"],
    ["risks", "Risks and tradeoffs"],
    ["findings", "Review findings"],
    ["tests", "Test evidence"],
    ["rollout", "Rollout and recovery"],
  ];
  const sections = fields
    .filter(([key]) => saved.report[key])
    .map(([key, label]) => ({
      key,
      label,
      ...renderProse(saved.report[key], useMarkdown),
    }));
  const walkthrough = (saved.report.walkthrough ?? []).map(
    ({ file, symbol, line, end, side, why, test, annotations = [] }) => ({
      file,
      symbol,
      line,
      end: end ?? null,
      side,
      why: renderProse(why, useMarkdown),
      test: renderProse(test, useMarkdown),
      annotations: annotations.map(({ start, end: noteEnd, body }) => ({
        start,
        end: noteEnd,
        body: renderProse(body, useMarkdown),
      })),
    }),
  );
  return {
    stale,
    submitted: saved.submitted.replace("T", " ").replace(/(:\d\d)(?:\.\d+)?Z$/, "$1 UTC"),
    base: saved.base,
    head: saved.head,
    sections,
    walkthrough,
  };
}

export async function shipData(repo, number, read) {
  const num = Number(number);
  const name = `${repo}#${num}`;
  const url = `https://github.com/${repo}/pull/${num}`;
  let detail;
  try {
    detail = await read(name);
  } catch (error) {
    return {
      status: 502,
      data: { view: "ship-detail", name, repo, number: num, url, error: error?.message ?? String(error), pull: null, report: null },
    };
  }
  const { pull, saved } = detail;
  const head = pull.head.sha;
  const base = pull.base.sha;
  const state = pull.merged ? "MERGED" : pull.state ? String(pull.state).toUpperCase() : "OPEN";
  return {
    status: 200,
    data: {
      view: "ship-detail",
      name,
      repo,
      number: num,
      url,
      error: null,
      pull: {
        node_id: pull.node_id,
        title: pull.title,
        state,
        draft: Boolean(pull.draft),
        read_at: detail.read_at ?? pull.updated_at ?? null,
        head,
        base,
        changed_files: pull.changed_files,
        additions: pull.additions,
        deletions: pull.deletions,
      },
      report: formatReport(saved, head, base),
    },
  };
}

export async function shipPage(repo, number, read) {
  const { status, data } = await shipData(repo, number, read);
  const title = data.pull ? data.pull.title : data.name;
  return spaResponse(title, data, status);
}
