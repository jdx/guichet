import { useEffect, useState } from "preact/hooks";
import { DeploymentRow } from "./components.jsx";
import { IconSync } from "./icons.jsx";

async function post(data) {
  const response = await fetch("/ui/approvals", {
    method: "POST", headers: { "content-type": "application/json" },
    redirect: "error", body: JSON.stringify(data),
  });
  if (!response.ok) throw Error();
  return response.json();
}

export function ApprovalsView() {
  const [history, setHistory] = useState(false);
  const [gates, setGates] = useState(null);
  const [data, setData] = useState(null);
  const [selected, select] = useState([]);
  const [busy, setBusy] = useState(false);
  const [message, tell] = useState("");
  const [error, fail] = useState(false);
  const [revision, refresh] = useState(0);
  const [code, setCode] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    select([]);
    setData(null);
    // Existing deployment gates keep their own review URLs and authorization.
    // Failure to read them must not block unrelated native confirmations.
    setGates(null);
    if (!history) fetch("/ui/inbox", {
      cache: "no-store", redirect: "error", signal: controller.signal,
    }).then(async response => {
      if (!response.ok) throw Error();
      const inbox = await response.json();
      if (!controller.signal.aborted) setGates({ rows: inbox.deployments.rows, incomplete: inbox.doubt || inbox.problems?.length });
    }).catch(() => { if (!controller.signal.aborted) setGates(false); });
    fail(false);
    fetch("/ui/approvals" + (history ? "?history=1" : ""), {
      cache: "no-store", redirect: "error", signal: controller.signal,
    }).then(async response => {
      if (!response.ok) throw Error();
      const queue = await response.json();
      if (!controller.signal.aborted) setData(queue);
    }).catch(() => { if (!controller.signal.aborted) fail(true); });
    return () => controller.abort();
  }, [history, revision]);

  async function confirm(decision) {
    setBusy(true);
    tell("Waiting for your passkey…");
    try {
      const register = decision === "enroll";
      const items = selected.map(({ provider, request }) => ({ provider, request }));
      const { id, options } = await post({ action: "start", decision, ...(register ? { code } : { items }) });
      const key = register
        ? await navigator.credentials.create({ publicKey: PublicKeyCredential.parseCreationOptionsFromJSON(options.publicKey) })
        : await navigator.credentials.get({ publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(options.publicKey) });
      const result = await post({ action: "finish", id, credential: key.toJSON() });
      tell(register ? "Passkey enrolled." : result.results.map(r => r.provider + "/" + r.id + " " + r.state).join(" · "));
    } catch {
      tell("Confirmation incomplete. Check history before retrying.");
    } finally {
      setCode("");
      refresh(n => n + 1);
      setBusy(false);
    }
  }

  return <section class="approvals">
    <div class="bar">
      <h1>Approvals</h1>
      <div class="buttons">
        <button class="btn" disabled={busy} onClick={() => setHistory(!history)}>{history ? "Pending" : "History"}</button>
        <button class="btn" disabled={busy} onClick={() => refresh(n => n + 1)}><IconSync /> Refresh</button>
      </div>
    </div>
    <p role="status">{message}</p>
    {error && <p role="alert">Cannot load approvals. Refresh to try again.</p>}
    {!data && !error && <p>Loading…</p>}
    {!history && gates === false && <p role="alert">Cannot check deployment gates. See Inbox for coverage.</p>}
    {!history && gates?.incomplete && <p>Coverage may be incomplete. <a href="/">Check Inbox for details</a>.</p>}
    {!history && gates?.rows?.length > 0 && <section>
      <h2>Deployment gates</h2>
      {gates.rows.map(item => <DeploymentRow key={item.run + item.environment} item={item} />)}
    </section>}
    {data && <>
      {!history && data.native === "enroll" && <div class="buttons">
        <label>Enrollment code <input type="password" autoComplete="off" value={code} onInput={e => setCode(e.currentTarget.value)} /></label>
        <button class="btn" disabled={!code || busy} onClick={() => confirm("enroll")}>Enroll dashboard passkey</button>
      </div>}
      <h2>{history ? "Recent decisions and closures" : "Waiting for review"}</h2>
      {!history && data.native === "ready" && <p>Select up to ten requests. Your passkey confirms the selected targets together.</p>}
      {!history && data.native === "disabled" && <p>Native decisions are unavailable for this account.</p>}
      {!data.rows.length && <p>{history ? "No closed requests." : "No pending provider requests."}</p>}
      <ul>{data.rows.map(row => {
        const { provider, request: r, state } = row;
        const name = provider + "/" + r.id;
        const checked = selected.includes(row);
        const external = r.mode === "external";
        return <li class="build-row" key={name}>
          <div>
            <div class="build-name">
              {!history && !external && data.native === "ready" && <input type="checkbox" aria-label={"Select " + name}
                disabled={busy || (!checked && selected.length >= 10)} checked={checked}
                onChange={() => select(checked ? selected.filter(item => item !== row) : [...selected, row])} />}
              <strong>{name}</strong>
              <span class={"build-state " + (r.risk === "high" ? "failed" : "")}>{r.risk} risk</span>
              <span>{external ? "External" : "Native"} · {state}</span>
            </div>
            <p><bdi>{r.title}</bdi></p>
            <p><bdi>{r.summary}</bdi></p>
            <p>Target <code>{r.target}</code></p>
            <div class="build-source">{state === "expired" ? "Expired " : history ? "Updated " : "Expires "}{new Date(
              (history && state !== "expired" ? row.updated : r.expires) * 1000).toLocaleString()}</div>
          </div>
          {r.url && <a href={r.url} rel="noreferrer" target="_blank">
            {external && !history ? "Review at " : "Details at "}{new URL(r.url).hostname}
          </a>}
        </li>;
      })}</ul>
      {data.truncated && <p>Showing the first 100 requests.</p>}
      {selected.length > 0 && <div class="buttons">
        <button disabled={busy} class="btn" onClick={() => confirm("approved")}>Approve {selected.length} with passkey</button>
        <button disabled={busy} class="btn" onClick={() => confirm("denied")}>Deny {selected.length} with passkey</button>
      </div>}
    </>}
  </section>;
}
