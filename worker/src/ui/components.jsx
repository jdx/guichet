import {
  BrandBell,
  IconActivity,
  IconAgents,
  IconAlertTriangle,
  IconBan,
  IconCheck,
  IconCheckCircle,
  IconChevronDown,
  IconChevronRight,
  IconClock,
  IconExternal,
  IconEyeOff,
  IconFileText,
  IconGitHub,
  IconInbox,
  IconLayers,
  IconMessage,
  IconParking,
  IconRocket,
  IconSearch,
  IconSettings,
  IconShieldAlert,
  IconShip,
  IconSync,
  IconUndo,
  IconX,
  IconXCircle,
} from "./icons.jsx";
import { repoOf, shortRepo } from "./api.js";

const NOTIFICATIONS = "https://github.com/notifications";
const num = (n) => Number(n ?? 0).toLocaleString("en");

export function Header({ view, onNavigate, data, stale, refreshing, live, onRefresh }) {
  const inboxCount =
    (data?.incidents?.count ?? 0) +
    (data?.deployments?.count ?? 0) +
    (data?.failures?.count ?? 0) +
    (data?.security?.count ?? 0) +
    (data?.waiting?.count ?? 0);
  const shipCount =
    (data?.ready?.count ?? 0) +
    (data?.unreviewed?.count ?? 0) +
    (data?.ci?.count ?? 0) +
    (data?.stuck?.count ?? 0) +
    (data?.rest?.rows?.length ?? 0);
  const agentsCount = data?.work?.rows?.length ?? 0;
  const settingsAlert = Boolean(data?.proof?.overdue || data?.problems?.length);

  const navClick = (target) => (e) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    e.preventDefault();
    onNavigate(target);
  };

  return (
    <header class="top">
      <a class="brand" href="/" onClick={navClick("inbox")}>
        <BrandBell />
        <b>guichet</b>
      </a>
      <nav aria-label="Work">
        <a href="/" aria-current={view === "inbox" ? "page" : undefined} onClick={navClick("inbox")}>
          <IconInbox />
          <span>Inbox</span>
          {inboxCount > 0 && <em class="nav-count">{num(inboxCount)}</em>}
        </a>
        <a
          href="/ship"
          aria-current={view === "ship" || view === "ship-detail" ? "page" : undefined}
          onClick={navClick("ship")}
        >
          <IconShip />
          <span>Ship</span>
          {shipCount > 0 && <em class="nav-count">{num(shipCount)}</em>}
        </a>
        <a href="/agents" aria-current={view === "agents" ? "page" : undefined} onClick={navClick("agents")}>
          <IconAgents />
          <span>Agents</span>
          {agentsCount > 0 && <em class="nav-count">{num(agentsCount)}</em>}
        </a>
        <a href="/approvals" aria-current={view === "approvals" ? "page" : undefined} onClick={navClick("approvals")}>
          <IconCheckCircle />
          <span>Approvals</span>
        </a>
        <a href="/builds" aria-current={view === "builds" ? "page" : undefined} onClick={navClick("builds")}>
          <IconLayers />
          <span>Builds</span>
        </a>
        <a href="/activity" aria-current={view === "activity" ? "page" : undefined} onClick={navClick("activity")}>
          <IconActivity />
          <span>Activity</span>
        </a>
        <a href="/sync" aria-current={view === "sync" ? "page" : undefined} onClick={navClick("sync")}>
          <IconSync />
          <span>Sync</span>
        </a>
        <a
          href="/settings"
          aria-current={view === "settings" ? "page" : undefined}
          onClick={navClick("settings")}
          class={settingsAlert ? "has-alert" : undefined}
        >
          <IconSettings />
          <span>Settings</span>
          {settingsAlert && <span class="alert-dot" aria-label="Attention needed" />}
        </a>
      </nav>
      {data && onRefresh && (
        <button
          type="button"
          id="state"
          class={`state-btn${stale ? " old" : ""}${data.sure ? "" : " unsure"}`}
          data-live={live ? "true" : "false"}
          onClick={onRefresh}
          disabled={refreshing}
          title={live ? "Live updates connected · Refresh now (R)" : "Refresh now (R)"}
        >
          <IconSync size={14} spin={refreshing} />
          <span>{data.state}</span>
        </button>
      )}
    </header>
  );
}

export function Banners({ data, outdated, onReload }) {
  return (
    <>
      {outdated && (
        <div class="doubt" id="old" role="status">
          <div class="doubt-head">
            <IconAlertTriangle size={17} />
            <b>This page is old</b>
          </div>
          <p>
            It is from {data.time} and couldn&apos;t be updated. What changed after that isn&apos;t here.
          </p>
          <p>
            <button type="button" class="btn-inline" onClick={onReload}>
              <IconSync size={14} /> Try again
            </button>
          </p>
        </div>
      )}
      {data.doubt && (
        <div class="doubt" id="doubt" role="status">
          <div class="doubt-head">
            <IconAlertTriangle size={17} />
            <b>{data.doubt.title}</b>
          </div>
          {data.doubt.reasons.map((reason, i) => (
            <p key={i}>{reason}</p>
          ))}
          <p>
            <a href={NOTIFICATIONS}>
              Look at GitHub&apos;s own list <IconExternal size={13} />
            </a>
          </p>
        </div>
      )}
      {data.problems?.length > 0 && (
        <div class="doubt" id="settings-warning">
          <div class="doubt-head">
            <IconAlertTriangle size={17} />
            <b>A setting is wrong</b>
          </div>
          {data.problems.map((problem, i) => (
            <p key={i}>{problem}</p>
          ))}
        </div>
      )}
    </>
  );
}

export function Toolbar({ view, data, query, onQuery, filterRef, onJump }) {
  const parts = [];
  if (view === "inbox") {
    if (data.incidents?.count) parts.push({ id: "incidents", label: `${num(data.incidents.count)} ${data.incidents.count === 1 ? "incident" : "incidents"}` });
    if (data.deployments?.count) parts.push({ id: "deployments", label: `${num(data.deployments.count)} ${data.deployments.count === 1 ? "deployment" : "deployments"}` });
    if (data.failures?.count) parts.push({ id: "failures", label: `${num(data.failures.count)} failed ${data.failures.count === 1 ? "workflow" : "workflows"}` });
    if (data.security?.count) parts.push({ id: "security", label: `${num(data.security.count)} security ${data.security.count === 1 ? "report" : "reports"}`, bad: true });
    if (data.waiting?.count) parts.push({ id: "waiting", label: `${num(data.waiting.count)} waiting` });
    if (data.inventory?.total) parts.push({ id: "inventory", label: `${num(data.inventory.total)} open` });
  } else if (view === "ship") {
    if (data.ready?.count) parts.push({ id: "ready", label: `${num(data.ready.count)} ready`, good: true });
    if (data.unreviewed?.count) parts.push({ id: "unreviewed", label: `${num(data.unreviewed.count)} missing a review` });
    if (data.ci?.count) parts.push({ id: "ci", label: `${num(data.ci.count)} CI only` });
    if (data.stuck?.count) parts.push({ id: "stuck", label: `${num(data.stuck.count)} stuck`, bad: true });
    if (data.rest?.rows?.length) parts.push({ id: "rest", label: `${num(data.rest.rows.length)} other` });
  } else if (view === "agents") {
    const n = data.work?.rows?.length ?? 0;
    if (n) parts.push({ id: "work", label: `${num(n)} active ${n === 1 ? "claim" : "claims"}` });
  }

  const emptySummary = !data.sure
    ? "Coverage is incomplete"
    : view === "inbox"
      ? data.blind
        ? "Nothing waiting that guichet can see"
        : "Inbox clear"
      : view === "ship"
        ? "No open pull requests"
        : view === "agents"
          ? "No active agent claims"
          : "Settings & system health";

  return (
    <div class="bar">
      <div class="summary" id="headline">
        {view === "settings" ? (
          <h1>Settings</h1>
        ) : parts.length > 0 ? (
          <div class="summary-chips">
            {!data.sure && <span class="at-least">At least</span>}
            {parts.map((part) => (
              <button
                key={part.id}
                type="button"
                class={`summary-chip${part.bad ? " bad" : part.good ? " good" : ""}`}
                onClick={() => onJump(part.id)}
              >
                {part.label}
              </button>
            ))}
          </div>
        ) : (
          <span class="all-clear">
            {data.sure && view !== "agents" && <IconCheckCircle size={16} />}
            <span>{emptySummary}</span>
          </span>
        )}
      </div>
      {view !== "settings" && (
        <div class="search-box">
          <IconSearch size={15} />
          <input
            ref={filterRef}
            id="filter"
            type="search"
            value={query}
            onInput={(e) => onQuery(e.currentTarget.value)}
            placeholder="Filter this view"
            aria-label="Filter this view"
          />
          {query ? (
            <button
              type="button"
              class="search-clear"
              aria-label="Clear filter"
              onClick={() => onQuery("")}
            >
              <IconX size={14} />
            </button>
          ) : (
            <kbd class="search-kbd">/</kbd>
          )}
        </div>
      )}
    </div>
  );
}

export function RepoPills({ repos, selectedRepo, onSelectRepo }) {
  if (repos.length < 2) return null;
  const total = repos.reduce((sum, [, count]) => sum + count, 0);
  return (
    <div class="repo-pills" role="group" aria-label="Filter by repository">
      <button
        type="button"
        class={`pill${!selectedRepo ? " active" : ""}`}
        aria-pressed={!selectedRepo}
        onClick={() => onSelectRepo("")}
      >
        All <span>{num(total)}</span>
      </button>
      {repos.map(([repo, count]) => {
        const active = selectedRepo === repo;
        return (
          <button
            key={repo}
            type="button"
            class={`pill${active ? " active" : ""}`}
            aria-pressed={active}
            title={repo}
            onClick={() => onSelectRepo(active ? "" : repo)}
          >
            {shortRepo(repo)} <span>{num(count)}</span>
          </button>
        );
      })}
    </div>
  );
}

export function Section({ id, title, count, icon, tone, children }) {
  return (
    <section id={`s-${id}`} class={tone ? `tone-${tone}` : undefined}>
      <h2 id={id}>
        {icon}
        <span>{title}</span>
        {count > 0 && <span class="count">{num(count)}</span>}
      </h2>
      <div class="section-rows">{children}</div>
    </section>
  );
}

export function FoldableRows({ id, rows, initialCount, moreLabel, expanded, onToggle, filtering, renderRow }) {
  const shouldFold = !filtering && initialCount != null && rows.length > initialCount + 2;
  const visible = shouldFold && !expanded ? rows.slice(0, initialCount) : rows;
  const hiddenCount = rows.length - visible.length;
  return (
    <>
      {visible.map(renderRow)}
      {shouldFold && (
        <div class="fold-bar" id={`more-${id}`}>
          <button type="button" class="fold-btn" aria-expanded={expanded} onClick={onToggle}>
            {expanded ? <IconChevronDown size={15} /> : <IconChevronRight size={15} />}
            <span>{expanded ? "Show fewer" : moreLabel ? moreLabel(hiddenCount) : `Show ${num(hiddenCount)} more`}</span>
          </button>
        </div>
      )}
    </>
  );
}

export function CheckBadge({ counts }) {
  if (!counts?.total) return null;
  const { total, running, failed } = counts;
  const done = total - running;
  const state = failed ? "failed" : running ? "pending" : "passed";
  const label = `${done} of ${total} checks finished, ${failed} failed, ${running} pending`;
  return (
    <span class={`check-badge ${state}`} role="img" aria-label={label} title={label}>
      {failed ? <IconXCircle size={14} /> : running ? <IconClock size={14} /> : <IconCheckCircle size={14} />}
      <span>
        {done}/{num(total)}
        {failed ? ` · ${num(failed)} failed` : ""}
      </span>
    </span>
  );
}

export function DeploymentRow({ item, selected }) {
  const id = `run-${item.run.split("/").pop()}-${encodeURIComponent(item.environment)}`;
  return (
    <div class={`row deploy-row${selected ? " selected" : ""}`} id={id} data-row-key={id}>
      <a class="title" href={item.run}>
        {item.title}
      </a>
      <span class="meta">{item.meta}</span>
      <div class="row-actions always">
        <a class="btn primary" href={item.next.url} aria-label={`${item.next.label}: ${item.title}`}>
          {item.note ? <IconExternal size={14} /> : <IconCheck size={15} />}
          <span>{item.next.label}</span>
        </a>
      </div>
    </div>
  );
}

/** Links to what runs after a failure. That one still counts until it has succeeded. */
export function NewerRun({ run }) {
  return run ? <> · <a class="newer-run" href={run.url}>{run.text}</a></> : null;
}

export function FailureRow({ item, selected, busy, onDone }) {
  const id = `failure-${item.runId}`;
  return (
    <div class={`row failure-row${selected ? " selected" : ""}`} id={id} data-row-key={id}>
      <a class="title" href={item.url}>
        {item.title}
      </a>
      <span class="meta">
        <span class="kind bad">Failed on main</span> · {item.meta}
        <NewerRun run={item.newer} />
      </span>
      <div class="row-actions">
        <button
          type="button"
          class="btn"
          disabled={busy}
          aria-label={`Done: ${item.title}`}
          title="Mark done (D)"
          onClick={() => onDone(item)}
        >
          <IconCheck size={14} />
          <span>Done</span>
        </button>
        <a class="icon-btn" href={item.url} target="_blank" rel="noopener noreferrer" aria-label={`Open ${item.title} on GitHub`}>
          <IconExternal size={15} />
        </a>
      </div>
    </div>
  );
}

export function SecurityRow({ item, selected }) {
  const id = `report-${item.url.split("/").pop()}`;
  return (
    <div class={`row reports${selected ? " selected" : ""}`} id={id} data-row-key={id}>
      <a class="title" href={item.url}>
        {item.title}
      </a>
      <span class="meta">
        <span class="kind">{item.why}</span> · {item.meta}
      </span>
    </div>
  );
}

export function ReportsRow({ reports }) {
  return (
    <div class="row reports" id="reports">
      <span class="title">{reports.title}</span>
      <span class="meta">
        <span class="kind">{reports.why}</span> ·{" "}
        {reports.repos.map((r, i) => (
          <span key={r.repo}>
            {i > 0 && ", "}
            <a href={r.url}>{r.repo}</a> ({num(r.count)})
          </span>
        ))}{" "}
        · {reports.meta}
      </span>
    </div>
  );
}

export function WaitingRow({ item, selected, busy, onDone, onIgnore, onIgnoreRepo }) {
  const id = `w${item.id}`;
  const repo = repoOf(item.name);
  return (
    <div class={`row wait${selected ? " selected" : ""}`} id={id} data-row-key={id}>
      <a class="title" href={item.url}>
        {item.title}
      </a>
      <span class="meta">
        <span class="kind">{item.why}</span> · {item.meta}
      </span>
      {item.text ? (
        <q class="said">{item.text}</q>
      ) : item.private ? (
        <span class="said muted">The text is private, so it is only on GitHub.</span>
      ) : null}
      <div class="row-actions does">
        <button
          type="button"
          class="btn"
          disabled={busy}
          aria-label={`Done: ${item.title}`}
          title="Mark done (D)"
          onClick={() => onDone(item)}
        >
          <IconCheck size={14} />
          <span>Done</span>
        </button>
        <button
          type="button"
          class="btn ghost"
          disabled={busy}
          aria-label={`Ignore: ${item.title}`}
          title="Ignore thread (I)"
          onClick={() => onIgnore(item)}
        >
          <IconEyeOff size={14} />
          <span>Ignore</span>
        </button>
        {item.repo_id != null && (
          <button
            type="button"
            class="icon-btn"
            disabled={busy}
            aria-label={`Ignore repository: ${repo}`}
            title={`Ignore repository ${repo}`}
            onClick={() => onIgnoreRepo(item.repo_id, repo)}
          >
            <IconBan size={15} />
          </button>
        )}
      </div>
    </div>
  );
}

function ShipMeta({ pull, stuck }) {
  if (stuck) {
    return (
      <span class="meta">
        <span class="repo-id">{pull.name}</span> · <span class="bad">{pull.why}</span>
        <ShipTags pull={pull} />
      </span>
    );
  }
  const hasSize = pull.size && (pull.size.additions != null || pull.size.deletions != null);
  const metaWithoutSize = hasSize
    ? pull.meta.replace(` · +${num(pull.size.additions)} −${num(pull.size.deletions)}`, "")
    : pull.meta;
  const parts = metaWithoutSize.split(" · ");
  const [first, ...rest] = parts;
  return (
    <span class="meta">
      <span class="repo-id">{first}</span>
      {hasSize && (
        <>
          {" · "}
          <span class="diff-stat">
            <span class="stat-add">+{num(pull.size.additions)}</span>{" "}
            <span class="stat-del">−{num(pull.size.deletions)}</span>
          </span>
        </>
      )}
      {rest.length > 0 && ` · ${rest.join(" · ")}`}
      <ShipTags pull={pull} />
    </span>
  );
}

function ShipTags({ pull }) {
  return (
    <>
      {pull.stack && (
        <span class="chip layer">
          <IconLayers size={12} />
          <span>
            Stack #{pull.stack.number} · {pull.stack.position}/{pull.stack.size}
          </span>
        </span>
      )}
      {pull.report_current != null && (
        <span class={`chip report-tag${pull.report_current ? "" : " outdated"}`}>
          <IconFileText size={12} />
          <span>{pull.report_current ? "Agent report" : "Outdated report"}</span>
        </span>
      )}
    </>
  );
}

export function ShipRow({ pull, stuck, selected, stackPos, busy, onPark, onOpenPull }) {
  const id = `pr-${pull.name}`;
  const [repo, numberStr] = pull.name.split("#");
  const number = Number(numberStr);
  const diffUrl = `/ship/${repo}/${number}`;
  const classes = [
    "row",
    "ship-row",
    selected ? "selected" : "",
    pull.stack ? "stacked" : "",
    stackPos ? `stack-${stackPos}` : "",
  ]
    .filter(Boolean)
    .join(" ");

  const openPull = (e) => {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button) return;
    if (onOpenPull) {
      e.preventDefault();
      onOpenPull(repo, number);
    }
  };

  const openRow = (e) => {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button) return;
    if (e.target instanceof Element && e.target.closest("a, button")) return;
    if (getSelection()?.toString()) return;
    if (onOpenPull) onOpenPull(repo, number);
    else location.assign(diffUrl);
  };

  return (
    <div class={classes} id={id} data-row-key={id} onClick={openRow}>
      <a class="title" href={diffUrl} onClick={openPull}>
        {pull.title}
      </a>
      <ShipMeta pull={pull} stuck={stuck} />
      <div class="ship-end">
        <button
          type="button"
          class="btn ghost park-btn"
          disabled={busy}
          aria-label={`Park: ${pull.title}`}
          title="Park pull request (P)"
          onClick={(e) => {
            e.stopPropagation();
            onPark(pull);
          }}
        >
          <IconParking size={14} />
          <span>Park</span>
        </button>
        <CheckBadge counts={pull.check_counts} />
        <a
          class="icon-btn github"
          href={pull.url}
          target="_blank"
          rel="noopener noreferrer"
          aria-label={`Open ${pull.name} on GitHub in a new tab`}
          title={`Open ${pull.name} on GitHub`}
        >
          <IconGitHub size={16} />
        </a>
      </div>
    </div>
  );
}

export function AgentRow({ claim, selected }) {
  const id = `claim-${claim.name}`;
  return (
    <div class={`row agent-row${selected ? " selected" : ""}`} id={id} data-row-key={id}>
      <a class="title" href={claim.url}>
        {claim.title}
      </a>
      <span class="meta">
        <span class="chip agent-chip">
          <IconAgents size={12} />
          <span>{claim.by.agent}</span>
        </span>
        {claim.by.session && <code class="session-code">{claim.by.session}</code>}
        <span>{claim.meta.replace(/^[^,]+,\s*/, "")}</span>
      </span>
      <div class="row-actions">
        <a class="icon-btn" href={claim.url} target="_blank" rel="noopener noreferrer" aria-label={`Open ${claim.name} on GitHub`}>
          <IconExternal size={15} />
        </a>
      </div>
    </div>
  );
}

export function Toast({ toast, onUndo, onDismiss }) {
  if (!toast) return null;
  return (
    <div class={`toast${toast.error ? " error" : ""}`} role="status" aria-live="polite">
      <span class="toast-text">{toast.message}</span>
      {toast.undo && (
        <button type="button" class="btn toast-undo" onClick={onUndo}>
          <IconUndo size={14} />
          <span>Undo</span>
        </button>
      )}
      <button type="button" class="icon-btn toast-close" aria-label="Dismiss" onClick={onDismiss}>
        <IconX size={14} />
      </button>
    </div>
  );
}

export const SECTION_ICONS = {
  deployments: <IconRocket size={15} />,
  failures: <IconXCircle size={15} />,
  security: <IconShieldAlert size={15} />,
  waiting: <IconMessage size={15} />,
  ready: <IconCheckCircle size={15} />,
  unreviewed: <IconMessage size={15} />,
  ci: <IconClock size={15} />,
  stuck: <IconAlertTriangle size={15} />,
  agents: <IconAgents size={15} />,
};
