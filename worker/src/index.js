// guichet's Worker. Cloudflare starts it every minute to check GitHub. The code
// for that is in `crates/guichet-worker`.
//
// `GET /` is the page, for whoever signed in with Cloudflare Access. `TAPS` are its buttons.
// They change guichet's own database and nothing on GitHub.
// `INBOX` and what `API` lists is for whoever has the token: the `guichet` command, and
// `/saved` and `/compared` for `scripts/independent-check`. `INBOX` is the content of the
// page. The CLI token also reads incident history. A provider key can only report
// work, builds or approval requests within its configured capabilities. `/pr` reads a public pull
// request, and `/read` a public issue or discussion. `/done` and `/ignore` do what the buttons do, and
// `/ignore` also what "Park" does.
// `ADVISORIES` shows security advisories that aren't published. It has a key of its own, which opens
// nothing else, and the token doesn't open it. The page and `INBOX` only show which ones are open.
// `POST /events` is for GitHub, which signs what it sends. guichet only takes from it that a
// pull request, issue or discussion has changed. `events.js` checks the signature.

import wasm from "../build/guichet_worker_bg.wasm";
import { api, check, collect, happened, initSync, merged, refresh, report, ship_pulls, tapped } from "../build/guichet_worker.js";
import { syncData, syncPage } from "./sync.js";
import { activity, activityData, preview } from "./activity.js";
import { advisories, openReports, owners } from "./advisories.js";
import { actionsIdentity } from "./oidc.js";
import { ceremony, ownerFor } from "./decisions.js";
import { providerApproval, publicRow } from "./approvals.js";
import { buildReport } from "./builds.js";
import { incident, providers } from "./providers.js";
import { repeated, signed } from "./events.js";
import { Host } from "./host.js";
import { LiveHub, connectLive, notifyLive, tabId } from "./live-hub.js";
import { shipMerge } from "./merge.js";
import { shipData, shipPage } from "./ship.js";
import APP from "../build/app.txt";
import DIAGRAM from "../build/diagram.txt";
import SYNTAX from "../build/syntax.txt";
import { faviconSvg } from "./brand.js";
import { reportPreview } from "./report-preview.js";
import { approveLink, errorPage, inbox, page, spaResponse, stuckHours } from "./page.js";

initSync({ module: wasm });

const API = ["GET /agent-inbox", "POST /incident", "POST /report-revision", "POST /report", "POST /feed", "POST /feed-read", "GET /status", "GET /signals", "GET /owners", "POST /activity", "GET /jobs", "GET /queues", "GET /list", "POST /run", "POST /pr", "POST /read", "POST /saved", "POST /compared", "POST /start", "POST /stop", "POST /done", "POST /ignore"];
const API_TOPICS = {
  "/incident": ["inbox"],
  "/start": ["inbox"],
  "/stop": ["inbox"],
  "/done": ["inbox"],
  "/ignore": ["inbox"],
  "/activity": ["inbox"],
  "/compared": ["inbox"],
  "/report": ["inbox", "ship"],
  "/feed-read": ["activity"],
};
const SHIP_EVENTS = new Set([
  "check_run",
  "check_suite",
  "status",
  "pull_request_review_thread",
]);
const ACTIVITY_SHIP_EVENTS = new Set([
  "pull_request_review",
  "pull_request_review_comment",
  "issue_comment",
]);
const ACTIVITY_EVENTS = new Set([
  "issues",
  "discussion",
  "discussion_comment",
]);

const INBOX = "GET /inbox";

const ADVISORIES = "GET /advisories";

const TAPS = { "POST /nothing-to-do": "nothing-to-do", "POST /undo": "undo", "POST /failure-done": "failure-done", "POST /undo-failure": "undo-failure", "POST /ignore": "ignore", "POST /unignore": "unignore", "POST /ignore-repository": "ignore-repository", "POST /unignore-repository": "unignore-repository", "POST /park": "park", "POST /unpark": "unpark", "POST /hide": "park", "POST /unhide": "unpark" };
/** The name of a pull request, as "Park" on the page sends it. */
const PULL = /^[\w.-]+\/[\w.-]+#\d+$/;

/** A failed attempt, as "Done" on the page sends it. */
const ATTEMPT = /^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/actions\/runs\/\d+\/attempts\/\d+$/;

const SCRIPTS = { "GET /app.js": APP, "GET /syntax.js": SYNTAX, "GET /diagram.js": DIAGRAM };
const SPA_ROUTES = new Set(["GET /", "GET /ship", "GET /agents", "GET /settings"]);

export { LiveHub };

export default {
  async scheduled(_controller, env, ctx) {
    // What went wrong with the check is in the database. This marks the run in
    // Cloudflare too.
    const host = new Host(env);
    if (!host.hasUser()) {
      try {
        return await collect(host, true);
      } finally {
        notifyLive(env, ctx, ["inbox", "activity", "sync"]);
      }
    }
    try {
      if (!(await check(host, settings(env)))) throw new Error("the check failed; see the status page");
    } finally {
      try {
        if (host.hasApp()) await collect(host, false);
      } finally {
        notifyLive(env, ctx, host.hasApp() ? ["inbox", "activity", "sync"] : ["inbox"]);
      }
    }
  },

  async queue({ messages }, env, ctx) {
    try {
      // Another run can be reading the same list, from before the change.
      const again = (await refresh(new Host(env))) && repeated(messages);
      if (again) await env.FEED_REFRESH?.send(again, { delaySeconds: 11 });
    } finally {
      notifyLive(env, ctx, ["inbox", "activity", "sync", "ship"]);
    }
  },

  async fetch(request, env, ctx) {
    const { pathname, searchParams } = new URL(request.url);
    const route = `${request.method} ${pathname}`;
    try {
      if (route === "GET /approvals" && (await isSignedIn(ctx))) {
        return spaResponse("Approvals", { view: "approvals" });
      }
      if (route === "GET /builds" && (await isSignedIn(ctx))) {
        return spaResponse("Builds", { view: "builds", ...(await builds(env)) });
      }
      if (route === "GET /ui/ws" && (await isSignedIn(ctx))) {
        if (!isFromHere(request)) return answer(403, { error: "this came from another site" });
        return connectLive(request, env);
      }
      if (route === "GET /sync" && (await isSignedIn(ctx))) {
        return syncPage(JSON.parse(await api(new Host(env), "/sync", "", settings(env))));
      }
      if (route === "GET /ui/sync" && (await isSignedIn(ctx))) {
        return answer(200, syncData(JSON.parse(await api(new Host(env), "/sync", "", settings(env)))));
      }
      if (route === "POST /activity/preview" && (await isSignedIn(ctx))) {
        if (!isFromHere(request)) return answer(403, { error: "this came from another site" });
        const link = await request.text();
        const match = /^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(issues|discussions|pull)\/[1-9]\d*$/.exec(link);
        if (!match) return answer(400, { error: "invalid activity link" });
        const path = match[1] === "pull" ? "/activity-pr" : "/read";
        const data = await api(new Host(env), path, JSON.stringify({ link }), settings(env));
        const copy = JSON.parse(data);
        if (copy.result === "busy") return answer(202, { busy: true });
        const post = preview(copy);
        return post ? answer(200, post) : answer(503, { error: "preview unavailable" });
      }
      if (route === "POST /activity/read" && (await isSignedIn(ctx))) {
        if (!isFromHere(request)) return answer(403, { error: "this came from another site" });
        const form = new URLSearchParams(await request.text());
        const marks = form.get("marks");
        if (!marks || marks.length > 65536) return answer(400, { error: "invalid read request" });
        await api(new Host(env), "/feed-read", marks, settings(env));
        notifyLive(env, ctx, ["activity"], tabId(request));
        if (request.headers.get("accept")?.includes("application/json")) {
          return answer(200, { ok: true });
        }
        return new Response(null, { status: 303, headers: { location: "/activity?" + searchParams, "cache-control": "no-store" } });
      }
      if (route === "GET /activity" && (await isSignedIn(ctx))) {
        return await activity(searchParams, request.cf?.timezone, async (filters) =>
          JSON.parse(await api(new Host(env), "/feed", JSON.stringify(filters), settings(env))),
        );
      }
      if (route === "GET /ui/activity" && (await isSignedIn(ctx))) {
        const { status, data } = await activityData(searchParams, request.cf?.timezone, async (filters) =>
          JSON.parse(await api(new Host(env), "/feed", JSON.stringify(filters), settings(env))),
        );
        return answer(status, data);
      }
      if (pathname.startsWith("/merge/")) {
        const response = await shipMerge(request, env, ctx, {
          readPulls: async () => JSON.parse(await ship_pulls(new Host(env))),
          onMerged: async (repo, numbers) => {
            try {
              await merged(new Host(env), repo, JSON.stringify(numbers));
            } catch {
              // GitHub already confirmed the merge; keep the response even if D1 hiccups.
            }
          },
        });
        if ((pathname === "/merge/now" || pathname === "/merge/auto") && response.ok) {
          notifyLive(env, ctx, ["inbox", "ship"], tabId(request));
        }
        return response;
      }
      const ship = /^GET \/ship\/([\w.-]+\/[\w.-]+)\/([1-9]\d*)$/.exec(route);
      if (ship && (await isSignedIn(ctx))) {
        return shipPage(ship[1], ship[2], async (name) =>
          JSON.parse(await api(new Host(env), "/ship", JSON.stringify(name), settings(env))),
        );
      }
      const uiShip = /^GET \/ui\/ship\/([\w.-]+\/[\w.-]+)\/([1-9]\d*)$/.exec(route);
      if (uiShip && (await isSignedIn(ctx))) {
        const { status, data } = await shipData(uiShip[1], uiShip[2], async (name) =>
          JSON.parse(await api(new Host(env), "/ship", JSON.stringify(name), settings(env))),
        );
        return answer(status, data);
      }
      if ((route === "POST /diff" || route === "POST /ship-status") && (await isSignedIn(ctx))) {
        if (!isFromHere(request)) return answer(403, { error: "this came from another site" });
        return answer(200, JSON.parse(await api(new Host(env), pathname, await request.text(), settings(env))));
      }
      if (route === "GET /preview/report" && (await isSignedIn(ctx))) return reportPreview();
      if (route === "GET /ui/inbox" && (await isSignedIn(ctx))) {
        try {
          return answer(200, inbox(await lists(env), request.cf?.timezone, { ...env, APPROVALS: undefined }));
        } catch (error) {
          return answer(500, { error: String(error?.message ?? error) });
        }
      }
      if (SPA_ROUTES.has(route) && (await isSignedIn(ctx))) {
        try {
          return page(await lists(env), request.cf?.timezone, env);
        } catch (error) {
          return errorPage(error?.message ?? error, request.cf?.timezone);
        }
      }
      if (route === "GET /favicon.svg" && (await isSignedIn(ctx))) {
        const badge = searchParams.get("badge");
        const inbox = badge === "inbox" || badge === "both";
        const ready = badge === "ready" || badge === "both";
        return new Response(faviconSvg({ inbox, ready }), {
          headers: {
            "content-type": "image/svg+xml; charset=utf-8",
            "cache-control": "no-cache",
            "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'",
            "x-content-type-options": "nosniff",
          },
        });
      }
      if (Object.hasOwn(SCRIPTS, route) && (await isSignedIn(ctx))) {
        const headers = { "content-type": "text/javascript; charset=utf-8", "cache-control": "no-cache", "x-content-type-options": "nosniff" };
        return new Response(SCRIPTS[route], { headers });
      }
      if (Object.hasOwn(TAPS, route) && (await isSignedIn(ctx))) {
        if (!isFromHere(request)) return answer(403, { error: "this came from another site" });
        const form = new URLSearchParams(await request.text());
        const [item, until, repo] = ["item", "until", "repo"].map((name) => Number(form.get(name) || NaN));
        const [pull, link] = [form.get("pull"), form.get("link")];
        const names = ["POST /failure-done", "POST /undo-failure"].includes(route) ? ATTEMPT.test(link) : ["POST /park", "POST /unpark", "POST /hide", "POST /unhide"].includes(route) ? PULL.test(pull) : Number.isSafeInteger(route.endsWith("-repository") ? repo : item);
        if (!names || (route === "POST /nothing-to-do" && !Number.isSafeInteger(until))) {
          return answer(400, { error: "the request is unreadable" });
        }
        await tapped(new Host(env), JSON.stringify({ action: TAPS[route], item, until, repo, pull, link }));
        notifyLive(env, ctx, ["inbox"], tabId(request));
        if (request.headers.get("accept")?.includes("application/json")) {
          return answer(200, inbox(await lists(env), request.cf?.timezone, { ...env, APPROVALS: undefined }));
        }
        return new Response(null, { status: 303, headers: { location: "/", "cache-control": "no-store" } });
      }
      if (route === "POST /ui/approvals" || route === "GET /ui/approvals") {
        const email = (await ctx.access?.getIdentity())?.email;
        if (!email) return answer(401, { error: "unauthorized" });
        const owner = ownerFor(request, env, email);
        const store = async op => JSON.parse(await api(new Host(env), "/approvals", JSON.stringify(op), settings(env)));
        if (request.method === "POST") return await ceremony(request, env, owner, store, answer);
        const list = await store({ op: "list", history: searchParams.get("history") === "1" });
        const enrolled = owner && await store({ op: "key", owner });
        return answer(200, { ...list, rows: list.rows.map(publicRow),
          native: enrolled ? "ready" : owner && env.APPROVAL_ENROLL_SHA256 ? "enroll" : "disabled" });
      }
      if (pathname === "/integrations/v1/approvals" && ["GET", "POST"].includes(request.method)) {
        const store = async op => JSON.parse(await api(new Host(env), "/approvals", JSON.stringify(op), settings(env)));
        if (request.method === "GET" && await hasToken(request, env.TOKEN_SHA256)) {
          const list = await store({ op: "list", history: searchParams.get("history") === "1" });
          return answer(200, { ...list, rows: list.rows.map(publicRow) });
        }
        const provider = providers(env)?.get(request.headers.get("x-guichet-provider"));
        if (!provider?.capabilities.includes("approvals") || !(await hasToken(request, provider.sha256))) {
          return answer(401, { error: "unauthorized" });
        }
        return await providerApproval(request, provider, store, answer);
      }
      if (route === "POST /integrations/v1/builds") {
        const provider = providers(env)?.get(request.headers.get("x-guichet-provider"));
        if (!provider?.capabilities.includes("builds")) return answer(401, { error: "unauthorized" });
        const identity = provider.oidc && await actionsIdentity(request, provider.oidc);
        if (provider.oidc ? !identity : !(await hasToken(request, provider.sha256))) {
          return answer(401, { error: "unauthorized" });
        }
        const build = await buildReport(request);
        if (!build) return answer(400, { error: "invalid build report" });
        if (identity && (build.repo !== identity.repo || !build.id.startsWith(identity.prefix) ||
            build.id === identity.prefix)) return answer(403, { error: "build is outside this workflow run" });
        const body = JSON.stringify({ provider: provider.name, build });
        const accepted = JSON.parse(await api(new Host(env), "/record-build", body, settings(env)));
        if (accepted) notifyLive(env, ctx, ["builds"]);
        return accepted ? answer(200, { accepted }) : answer(409, { error: "stale or conflicting build" });
      }
      if (route === "GET /ui/builds" && (await isSignedIn(ctx))) return answer(200, await builds(env));
      if (route === "GET /integrations/v1/builds" && (await hasToken(request, env.TOKEN_SHA256))) {
        return answer(200, JSON.parse(await api(new Host(env), "/builds", "", settings(env))));
      }
      if (route === "POST /integrations/v1/work") {
        const name = request.headers.get("x-guichet-provider");
        const connection = providers(env)?.get(name);
        if (!connection?.capabilities.includes("work") || !(await hasToken(request, connection.sha256))) {
          return answer(401, { error: "unauthorized" });
        }
        const report = await incident(request);
        if (!report) return answer(400, { error: "invalid incident report" });
        const { delay, dispatch } = connection.routes.get(report.kind) ?? connection;
        const body = JSON.stringify({ provider: name, delay, dispatch, report });
        const accepted = JSON.parse(await api(new Host(env), "/provider-work", body, settings(env)));
        if (accepted) notifyLive(env, ctx, ["inbox"]);
        return accepted ? answer(200, { accepted }) : answer(409, { error: "stale or conflicting report" });
      }
      if ((route === "GET /integrations/v1/history" && (await hasToken(request, env.TOKEN_SHA256))) ||
          (route === "GET /ui/incidents" && (await isSignedIn(ctx)))) {
        const before = Number(searchParams.get("before") ?? Number.MAX_SAFE_INTEGER);
        if (!Number.isSafeInteger(before) || before < 1) return answer(400, { error: "invalid cursor" });
        return answer(200, JSON.parse(await api(new Host(env), "/provider-history", String(before), settings(env))));
      }
      if (route === INBOX && (await hasToken(request, env.TOKEN_SHA256))) {
        return answer(200, inbox(await lists(env), request.cf?.timezone, env));
      }
      if (API.includes(route) && (await hasToken(request, env.TOKEN_SHA256))) {
        const found = JSON.parse(await api(new Host(env), pathname, await request.text(), settings(env)));
        if (pathname === "/feed" && !found.coverage && found.checked === null && env.FEED_REFRESH) ctx.waitUntil(env.FEED_REFRESH.send("refresh"));
        if (Object.hasOwn(API_TOPICS, pathname)) notifyLive(env, ctx, API_TOPICS[pathname]);
        return answer(200, pathname === "/pr" ? withLink(found, env) : found);
      }
      if (route === ADVISORIES && (await hasToken(request, env.ADVISORIES_TOKEN_SHA256))) {
        const accounts = owners(searchParams.get("owners"));
        if (!accounts) return answer(400, { error: "name the accounts, such as ?owners=octocat,octo-org" });
        const found = await advisories(env, accounts);
        // So that a request that read nothing doesn't look like one that found nothing.
        return answer(!found.repositories_read && !found.complete ? 502 : 200, found);
      }
      if (route === "POST /events" && env.WEBHOOK_SECRET) {
        const event = await signed(request, env.WEBHOOK_SECRET);
        if (event) {
          const host = new Host(env);
          const wake = await happened(host, event.name, event.body);
          // Give GitHub time to show the change. If publishing fails the scheduled
          // scan still sees the durable wake recorded above.
          if (wake && env.FEED_REFRESH && host.hasApp()) {
            ctx.waitUntil(env.FEED_REFRESH.send("refresh", { delaySeconds: 11 }));
          }
          if (host.hasWrites()) {
            const topics = event.name === "workflow_run"
              ? ["inbox", "activity"]
              : event.name === "workflow_job"
              ? ["builds"]
              : event.name === "pull_request"
                ? ["inbox", "activity", "ship"]
                : ACTIVITY_SHIP_EVENTS.has(event.name)
                  ? ["activity", "ship"]
                  : ACTIVITY_EVENTS.has(event.name)
                    ? ["activity"]
                    : SHIP_EVENTS.has(event.name)
                      ? ["ship"]
                      : [];
            if (topics.length) notifyLive(env, ctx, topics);
          }
          return new Response(null, { status: 204 });
        }
      }
    } catch (error) {
      return answer(500, { error: String(error?.message ?? error) });
    }
    return answer(401, { error: "unauthorized" });
  },
};

/** The settings that the code in Rust needs. */
function settings({ MACHINES, REVIEWERS, APPROVAL_CHECK }) {
  return JSON.stringify({ MACHINES, REVIEWERS, APPROVAL_CHECK });
}

/** Turn the pull requests that only lack the user's approval into the link for it. */
function withLink({ approval: { unapproved = [], ...approval }, ...found }, env) {
  return { ...found, approval: { ...approval, approve: approveLink(unapproved, env.APPROVALS) } };
}

/** What the Builds page shows. */
async function builds(env) {
  const read = async (path) => JSON.parse(await api(new Host(env), path, "", settings(env)));
  const [reported, queues] = await Promise.all([read("/builds"), read("/queues")]);
  return { ...reported, queues };
}

/** What the page and `guichet inbox` are made of. */
async function lists(env) {
  const host = new Host(env);
  const row = JSON.parse(await report(host, stuckHours(env.STUCK_HOURS).hours));
  if (!host.hasApp()) {
    delete row.inventory;
    row.inventory_unavailable = "Open work is unavailable without a GitHub App.";
  }
  if (!providers(env)) row.provider_error = "Check the INTEGRATIONS and WORK_PROVIDERS settings.";
  const { security } = row.waiting;
  if (security.length) row.advisories = await openReports(env, security);
  return row;
}

// Cloudflare sets `ctx.access` only for a request that Access let through. The
// Worker's other addresses have no login in front, so there it is missing. A
// machine login has no email address.
async function isSignedIn(ctx) {
  return Boolean((await ctx.access?.getIdentity())?.email);
}

// Other sites can send a form here too, and the browser adds the login to it. It also says
// where the form is from, and a page can't change that.
function isFromHere(request) {
  const site = request.headers.get("sec-fetch-site") ?? "same-origin";
  return request.headers.get("origin") === new URL(request.url).origin && site === "same-origin";
}

// The Worker knows only the SHA-256 of a token, so nothing that can be read
// in Cloudflare lets anyone in.
async function hasToken(request, sha256) {
  const [scheme, token] = (request.headers.get("authorization") ?? "").split(" ");
  const expected = sha256?.trim().toLowerCase();
  if (scheme !== "Bearer" || !token || !/^[0-9a-f]{64}$/.test(expected ?? "")) {
    return false;
  }
  const digest = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token)),
  );
  return crypto.subtle.timingSafeEqual(digest, Uint8Array.fromHex(expected));
}

function answer(status, body) {
  return Response.json(body, { status, headers: { "cache-control": "no-store" } });
}
