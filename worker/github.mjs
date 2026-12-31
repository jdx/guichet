// A stand-in for the parts of GitHub that guichet reads, for tests.

import { createHash } from "node:crypto";
import { createServer } from "node:http";

export class GitHub {
  /** In GitHub's order: the thread it notified about last comes first. */
  list = [];
  requests = [];
  /** What else there is to read, by path. A string is a redirect. */
  pages = { "/search/issues": { total_count: 0, incomplete_results: false, items: [] } };
  down = false;
  /** The user's hourly limit is used up. */
  usedUp = false;
  /** So long GraphQL takes, in milliseconds. */
  delay = 0;
  /** What `app` answers for a path of the app's login. */
  app;

  constructor(threads) {
    for (let id = 0; id < threads; id++) this.list.push(thread(id, id * 60));
  }

  notify(id, change) {
    this.list = [thread(id, 0, change), ...this.list.filter((t) => t.id !== String(id))];
  }

  /** `forward.mjs` passes on what comes to its port. */
  async listen(socket) {
    const server = createServer((request, response) => this.#answer(request, response));
    await new Promise((done) => server.listen(socket, done));
    return server;
  }

  #answer(request, response) {
    const url = new URL(request.url, "http://localhost");
    const { method, headers } = request;
    this.requests.push({ method, path: url.pathname, authorization: headers.authorization });
    if (this.down) return response.writeHead(503).end();
    const login = this.app?.(this.requests.at(-1), request);
    if (login) {
      login.then(([status, body, extra]) => response.writeHead(status, extra).end(JSON.stringify(body)));
      return;
    }
    if (["/notifications", "/user"].includes(url.pathname)) {
      response.setHeader("x-ratelimit-limit", 5000);
      response.setHeader("x-ratelimit-remaining", this.usedUp ? 0 : 5000);
      response.setHeader("x-ratelimit-reset", Math.floor(Date.now() / 1000) + 1800);
      if (this.usedUp) return response.writeHead(403).end("{}");
    }
    if (url.pathname === "/graphql") {
      setTimeout(() => response.end(JSON.stringify(this.pages["/graphql"])), this.delay);
      return;
    }
    if (url.pathname !== "/notifications") {
      const found = this.pages[url.pathname];
      if (typeof found === "string") return response.writeHead(301, { location: found }).end("{}");
      return response.writeHead(found ? 200 : 404).end(JSON.stringify(found ?? {}));
    }
    const size = Number(url.searchParams.get("per_page"));
    const page = Number(url.searchParams.get("page") ?? 1);
    const body = JSON.stringify(this.list.slice((page - 1) * size, page * size));
    const etag = `W/"${createHash("sha256").update(body).digest("hex")}"`;
    const last = Math.ceil(this.list.length / size);
    const link = `<https://api.github.com/notifications?per_page=${size}&page=${last}>; rel="last"`;
    const unchanged = headers["if-none-match"] === etag;
    this.requests.at(-1).unchanged = unchanged;
    response.writeHead(unchanged ? 304 : 200, { etag, ...(last > 1 && { link }) });
    response.end(unchanged ? undefined : body);
  }
}

function thread(id, age, change) {
  return {
    id: String(id),
    updated_at: `${new Date(Date.now() - age * 1000).toISOString().slice(0, 19)}Z`,
    reason: "mention",
    subject: {
      title: `Example ${id} "é🦀"`,
      type: "Issue",
      url: `https://api.github.com/repos/example/widget/issues/${id}`,
      latest_comment_url: null,
      ...change,
    },
    repository: { id: 1, full_name: "example/widget", private: true },
  };
}
