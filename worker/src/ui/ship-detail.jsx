import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { fetchShipDetail } from "./api.js";
import { TAB_ID, subscribeLive } from "./live.js";
import {
  IconAlertTriangle,
  IconArrowLeft,
  IconChevronsUpDown,
  IconExternal,
  IconFileText,
  IconGitHub,
  IconGitMerge,
  IconLayers,
} from "./icons.jsx";

const CHECK_INTERVAL = 60_000;
const FAST_CHECK_INTERVAL = 10_000;
const ON_RETURN = 10_000;
const FAST_POLL_LIMIT = 12;
const LOCKFILE = /(?:^|\/)(?:[^/]+\.lock|(?:pnpm|aube)-lock\.yaml|package-lock\.json)$/;
const num = (n) => Number(n ?? 0).toLocaleString("en");

function Prose({ block }) {
  if (!block) return null;
  if (block.html != null) {
    // HTML is produced server-side by markdown-it with html: false, images disabled, and http(s) link validation.
    return <div class="prose" dangerouslySetInnerHTML={{ __html: block.html }} />;
  }
  return <p>{block.plain}</p>;
}

function ReportBody({ report, stale }) {
  const lead = report.sections.filter((s) => s.key === "overview" || s.key === "decision");
  const details = report.sections.filter((s) => s.key !== "overview" && s.key !== "decision");
  return (
    <>
      {stale && (
        <p class="report-stamp note">
          Submitted {report.submitted} · Base {report.base.slice(0, 8)} · Head {report.head.slice(0, 8)}
        </p>
      )}
      {lead.map((section) => (
        <section key={section.key} class={`${section.key} report-lead`}>
          <h3>{section.label}</h3>
          <Prose block={section} />
        </section>
      ))}
      {details.length > 0 && (
        <div class="report-grid">
          {details.map((section) => (
            <section key={section.key} class={`${section.key} report-card`}>
              <h3>{section.label}</h3>
              <Prose block={section} />
            </section>
          ))}
        </div>
      )}
      {report.walkthrough?.length > 0 && (
        <section class="tour">
          <div class="tour-head">
            <h3>Code tour</h3>
            <span class="meta">
              {report.walkthrough.length} {report.walkthrough.length === 1 ? "step" : "steps"}
            </span>
          </div>
          <ol>
            {report.walkthrough.map((step, i) => (
              <li key={i}>
                <div class="tour-step-head">
                  <div class="tour-step-title">
                    <small>
                      Step {i + 1} of {report.walkthrough.length}
                    </small>
                    <h3>{step.symbol}</h3>
                  </div>
                  <code class="location">
                    {step.file} · {step.side} line {step.line}
                    {step.end && step.end !== step.line ? `–${step.end}` : ""}
                  </code>
                </div>
                <div class="tour-why">
                  <Prose block={step.why} />
                </div>
                {!stale && (
                  <div
                    class="excerpt"
                    data-file={step.file}
                    data-line={step.line}
                    data-side={step.side}
                    data-end={step.end ?? ""}
                  >
                    Excerpt unavailable until the file loads.
                  </div>
                )}
                {step.annotations?.map((note, n) => (
                  <div key={n} class="tour-note" data-start={note.start} data-end={note.end}>
                    <button type="button" disabled>
                      {n + 1} · L{note.start}
                      {note.start === note.end ? "" : `–${note.end}`}
                    </button>
                    <Prose block={note.body} />
                  </div>
                ))}
                <div class="note tour-verify">
                  Verification · <Prose block={step.test} />
                </div>
              </li>
            ))}
          </ol>
        </section>
      )}
    </>
  );
}

function mergeAction(plan) {
  if (!plan || plan.blocked) return null;
  if (plan.canMerge) return "now";
  if (plan.canMerge === false && plan.canEnable && !plan.automatic) return "auto";
  return null;
}

function MergePanel({
  id,
  dataId,
  slot,
  repo,
  number,
  plan,
  stale,
  prState,
  isDraft,
  mergeMode,
  mergeMessage,
  scope,
  confirmList,
  mergeBtnRef,
  cancelBtnRef,
  onStartMerge,
  onConfirmMerge,
  onCancelMerge,
  onStackClick,
}) {
  const action = mergeAction(plan);
  const isTop = slot === "top";
  const isOpen = prState === "OPEN" && !isDraft;
  return (
    <div id={id} class="merge-panel" data-id={dataId}>
      {plan?.stack && (
        <div id={isTop ? "layers" : undefined} class="layers-bar">
          <small>
            <IconLayers size={13} />
            <span>Stack #{plan.stack}</span>
          </small>
          {plan.members.map((member, idx) => (
            <span key={member.number} class="layer-step">
              <a
                href={`/ship/${repo}/${member.number}`}
                aria-current={member.number === number ? "page" : undefined}
                onClick={onStackClick(repo, member.number)}
              >
                #{member.number} · {member.head.slice(0, 8)}
              </a>
              {idx + 1 < plan.members.length && <span class="meta">→</span>}
            </span>
          ))}
        </div>
      )}

      <div class="merge-actions">
        {!stale && isOpen && plan && mergeMode === "idle" && (
          <>
            {action && (
              <button
                ref={mergeBtnRef}
                type="button"
                class="btn primary main"
                onClick={() => onStartMerge("confirm-" + action, slot)}
              >
                <IconGitMerge size={14} />
                <span>{action === "now" ? "Merge" : "Auto-merge"}{scope}…</span>
              </button>
            )}
            {plan.automatic && <span class="meta">Auto-merge on</span>}
            {action ? (
              <span class="meta">
                {plan.stack ? "One squash per PR" : "Squash"} into {plan.branch}
              </span>
            ) : !plan.blocked && !plan.automatic && (
              <span class="meta">{plan.canMerge === false ? "Waiting for GitHub’s merge requirements. Auto-merge unavailable." : "Merge readiness unknown."}</span>
            )}
          </>
        )}

        {!stale && isOpen && plan && (mergeMode === "confirm-now" || mergeMode === "confirm-auto") && (
          <div class="merge-confirm">
            <p>
              {mergeMode === "confirm-auto" ? "Enable auto-merge for " : "Squash and merge "}
              {confirmList} into {plan.branch}?
            </p>
            {mergeMode === "confirm-auto" && (
              <div class="note">
                GitHub waits for its merge rules. Later pushes can still merge automatically.
              </div>
            )}
            <div class="merge-confirm-btns">
              <button
                type="button"
                class="btn primary main"
                onClick={() => onConfirmMerge(mergeMode === "confirm-auto" ? "auto" : "now")}
              >
                {mergeMode === "confirm-auto" ? "Enable auto-merge" : "Confirm merge"}
              </button>
              <button
                ref={cancelBtnRef}
                type="button"
                class="btn"
                onClick={() => onCancelMerge(slot)}
              >
                Cancel
              </button>
            </div>
          </div>
        )}
      </div>

      {mergeMessage.text && (
        <p class={mergeMessage.error ? "doubt" : "note"} role={isTop ? "status" : undefined}>
          {mergeMessage.text}
        </p>
      )}
    </div>
  );
}

export function ShipDetailView({ initial, repo, number, onBack, onOpenPull, onPullClosed }) {
  const name = `${repo}#${number}`;
  const matchesInitial = initial?.view === "ship-detail" && initial.name === name;
  const initialPullState = matchesInitial ? (initial.pull?.state ?? "OPEN") : "OPEN";
  const initialPullDraft = matchesInitial ? Boolean(initial.pull?.draft) : false;
  const [data, setData] = useState(() => (matchesInitial ? initial : null));
  const [loading, setLoading] = useState(() => !matchesInitial);
  const [stale, setStale] = useState(false);
  const [prState, setPrState] = useState(initialPullState);
  const [isDraft, setIsDraft] = useState(initialPullDraft);
  const [plan, setPlan] = useState(null);
  const [mergeMode, setMergeMode] = useState("idle"); // idle | confirm-now | confirm-auto | submitted
  const [mergeSource, setMergeSource] = useState("top"); // top | bottom
  const [mergeMessage, setMergeMessage] = useState({ text: "", error: false });
  const [checks, setChecks] = useState({ text: "Reading checks and review threads…", tone: "note", bar: null });
  const [diffStatus, setDiffStatus] = useState({ text: "Loading changes…", tone: "note", loaded: 0, more: false, retry: false });
  const [allExpanded, setAllExpanded] = useState(false);

  const reportRef = useRef(null);
  const patchesRef = useRef(null);
  const mountedRef = useRef(true);
  const initialRef = useRef(initial);
  const staleRef = useRef(false);
  const prStateRef = useRef(initialPullState);
  const isDraftRef = useRef(initialPullDraft);
  const submittedRef = useRef(false);
  const mergeInFlightRef = useRef(false);
  const mergeUnconfirmedRef = useRef(false);
  const pendingMergeRef = useRef(null); // "pending" | "enqueued" | null
  const fastPollsRef = useRef(0);
  const pollCtrlRef = useRef({ fast: null, stop: null });
  const onPullClosedRef = useRef(onPullClosed);
  onPullClosedRef.current = onPullClosed;
  const cancelBtnRefs = useRef({ top: null, bottom: null });
  const mergeBtnRefs = useRef({ top: null, bottom: null });
  const diffCtrlRef = useRef({ page: 1, loading: false, load: null, highlighter: null, jobs: Promise.resolve(), excerpts: new WeakMap() });

  useEffect(() => () => {
    mountedRef.current = false;
  }, []);

  // Reset and fetch PR detail when navigating to another PR.
  useEffect(() => {
    staleRef.current = false;
    submittedRef.current = false;
    mergeInFlightRef.current = false;
    mergeUnconfirmedRef.current = false;
    pendingMergeRef.current = null;
    fastPollsRef.current = 0;
    setStale(false);
    setPlan(null);
    setMergeMode("idle");
    setMergeSource("top");
    setMergeMessage({ text: "", error: false });
    setChecks({ text: "Reading checks and review threads…", tone: "note", bar: null });
    setDiffStatus({ text: "Loading changes…", tone: "note", loaded: 0, more: false, retry: false });
    setAllExpanded(false);
    if (patchesRef.current) patchesRef.current.replaceChildren();
    diffCtrlRef.current.page = 1;
    diffCtrlRef.current.loading = false;
    diffCtrlRef.current.excerpts = new WeakMap();

    const boot = initialRef.current;
    if (boot?.view === "ship-detail" && boot.name === name) {
      initialRef.current = null;
      const bootState = boot.pull?.state ?? "OPEN";
      const bootDraft = Boolean(boot.pull?.draft);
      prStateRef.current = bootState;
      isDraftRef.current = bootDraft;
      setPrState(bootState);
      setIsDraft(bootDraft);
      setData(boot);
      setLoading(false);
      return;
    }
    prStateRef.current = "OPEN";
    isDraftRef.current = false;
    setPrState("OPEN");
    setIsDraft(false);
    const controller = new AbortController();
    setLoading(true);
    setData(null);
    fetchShipDetail(repo, number, controller.signal)
      .then((next) => {
        if (controller.signal.aborted) return;
        const nextState = next.pull?.state ?? "OPEN";
        const nextDraft = Boolean(next.pull?.draft);
        prStateRef.current = nextState;
        isDraftRef.current = nextDraft;
        setPrState(nextState);
        setIsDraft(nextDraft);
        setData(next);
        setLoading(false);
      })
      .catch((error) => {
        if (controller.signal.aborted) return;
        setData({ view: "ship-detail", name, repo, number, url: `https://github.com/${repo}/pull/${number}`, error: error.message, pull: null, report: null });
        setLoading(false);
      });
    return () => controller.abort();
  }, [name, number, repo]);

  const markOutdated = useCallback(() => {
    if (staleRef.current) return;
    staleRef.current = true;
    setStale(true);
    if (!submittedRef.current && prStateRef.current === "OPEN") {
      setMergeMessage({ text: "Reload to review the current revision before merging.", error: false });
    }
  }, []);

  const requestMerge = useCallback(
    async (action, revision) => {
      if (!data?.pull) throw new Error("Pull request not loaded.");
      const response = await fetch(`/merge/${action}`, {
        method: "POST",
        headers: { "content-type": "application/json", "x-guichet-tab": TAB_ID },
        body: JSON.stringify({
          pull: data.name,
          id: data.pull.node_id,
          head: data.pull.head,
          base: data.pull.base,
          revision,
        }),
        redirect: "error",
        signal: AbortSignal.timeout(50_000),
      });
      const result = await response.json();
      if (!response.ok) throw new Error(result.error || "Merging is unavailable.");
      return result;
    },
    [data],
  );

  // Ship may still list this pull request. Say so in the same step that shows its state: an
  // ordinary effect runs after the paint, so going back before that would leave it listed.
  useLayoutEffect(() => {
    if (data?.pull && (prStateRef.current !== "OPEN" || isDraftRef.current)) onPullClosedRef.current?.();
  }, [data?.name, data?.pull]);

  // Refresh checks and the merge plan on push updates, return to tab, and every minute
  // while visible, stopping if the head changes or the PR closes/merges.
  useEffect(() => {
    if (!data?.pull) return;
    const pullName = data.name;
    const expectedHead = data.pull.head;
    const detailReadMs = Date.parse(data.pull.read_at ?? "");
    let minFreshMs = Number.isFinite(detailReadMs) ? detailReadMs : 0;
    let lastAppliedReadMs = minFreshMs;
    let fastConfirmedOpen = false;
    let cancelled = false;
    let nextRead = 0;
    let lastStart = 0;
    let lastReadAt = 0;
    let reading = false;
    let pendingPush = false;
    let pendingPushLatest = false;
    let missedWhileHidden = false;
    let pendingEventAt = 0;
    let staleEventRetries = 0;
    let timer;
    let busyReads = 0;
    let lastCounts = "";
    const PUSH_COOLDOWN = 2_000;
    // Matches the server's 10s READ_PAUSE plus a small margin.
    const READ_PAUSE_RETRY = 11_000;

    if (prStateRef.current !== "OPEN") {
      setMergeMessage({ text: prStateRef.current === "MERGED" ? "Merged." : "Closed without merging.", error: false });
    } else if (isDraftRef.current) {
      setMergeMessage({ text: "Drafts, forks and release pull requests can't merge here.", error: false });
    }

    let previousPlan;
    let planRead = 0;
    const refreshPlan = async () => {
      if (submittedRef.current || prStateRef.current !== "OPEN" || isDraftRef.current) return;
      // A settled retry can overtake the read started before GitHub was busy.
      const read = ++planRead;
      try {
        const next = await requestMerge("plan");
        if (read !== planRead || cancelled || staleRef.current || submittedRef.current || prStateRef.current !== "OPEN" || isDraftRef.current) return;
        if (previousPlan?.revision !== next.revision || mergeAction(previousPlan) !== mergeAction(next)) {
          setMergeMode("idle");
        }
        previousPlan = next;
        setPlan(next);
        setMergeMessage({ text: next.blocked || "", error: false });
      } catch (error) {
        if (read !== planRead || cancelled || staleRef.current || submittedRef.current || prStateRef.current !== "OPEN" || isDraftRef.current) return;
        previousPlan = null;
        setPlan(null);
        setMergeMode("idle");
        setMergeMessage({ text: error.message, error: false });
      }
    };

    const showChecks = async (forceLatest = false, isFastPoll = false) => {
      clearTimeout(timer);
      if (cancelled || staleRef.current || document.hidden || reading) return;
      if (prStateRef.current === "MERGED" && lastReadAt > 0) return;
      let latest = Boolean(forceLatest);
      if (missedWhileHidden) {
        missedWhileHidden = false;
        nextRead = 0;
        if (prStateRef.current === "CLOSED") latest = true;
      }
      if (prStateRef.current === "CLOSED" && !latest && lastReadAt > 0) return;
      if (!latest) {
        const wait = nextRead - Date.now();
        if (wait > 0) {
          timer = setTimeout(() => showChecks(false), wait);
          return;
        }
      }
      reading = true;
      lastStart = Date.now();
      if (!busyReads && prStateRef.current === "OPEN" && !isDraftRef.current) void refreshPlan();
      const useFast = Boolean(isFastPoll && fastPollsRef.current > 0);
      const wantLatest = Boolean(latest || useFast);
      let delay = CHECK_INTERVAL;
      let isBusy = false;
      let retryFresh = false;
      let readSucceeded = false;
      let wasStaleCopy = false;
      try {
        const response = await fetch("/ship-status", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(wantLatest ? { pull: pullName, latest: true } : pullName),
          signal: AbortSignal.timeout(60_000),
        });
        if (!response.ok) throw new Error();
        const result = await response.json();
        if (cancelled || staleRef.current) return;
        if (result.busy) {
          isBusy = true;
          if (++busyReads <= 3) delay = 3000;
          else {
            setChecks({ text: lastCounts + "Still waiting for updated checks and review threads…", tone: "doubt", bar: null });
          }
          return;
        }
        readSucceeded = true;
        const readMs = Date.parse(result.read);
        const freshThreshold = Math.max(pendingEventAt, minFreshMs);
        const olderThanApplied = Boolean(Number.isFinite(readMs) && lastAppliedReadMs > 0 && readMs < lastAppliedReadMs);
        const staleCopy = Boolean((freshThreshold && Number.isFinite(readMs) && readMs < freshThreshold) || olderThanApplied);
        wasStaleCopy = staleCopy;
        const nextState = result.state ? String(result.state).toUpperCase() : "OPEN";
        const nextDraft = Boolean(result.draft);
        let planRefreshed = false;
        let accepted = false;
        if (!staleCopy) {
          minFreshMs = 0;
          if (Number.isFinite(readMs)) lastAppliedReadMs = Math.max(lastAppliedReadMs, readMs);
          if (nextState !== "OPEN") {
            // Keep confirmed MERGED state terminal; never downgrade it to CLOSED.
            if (prStateRef.current !== "MERGED" || nextState === "MERGED") accepted = true;
            if (prStateRef.current !== "MERGED") {
              const wasOpen = prStateRef.current === "OPEN";
              prStateRef.current = nextState;
              isDraftRef.current = nextDraft;
              pendingMergeRef.current = null;
              fastPollsRef.current = 0;
              pendingEventAt = 0;
              staleEventRetries = 0;
              setPrState(nextState);
              setIsDraft(nextDraft);
              setMergeMode("submitted");
              setMergeMessage({ text: nextState === "MERGED" ? "Merged." : "Closed without merging.", error: false });
              if (wasOpen) onPullClosedRef.current?.();
            }
          } else if (prStateRef.current !== "MERGED" && (prStateRef.current !== "CLOSED" || wantLatest)) {
            accepted = true;
            // Never revert a confirmed merge, and only reopen a closed diff from a fresh latest read.
            const reopened = prStateRef.current === "CLOSED";
            if (reopened) {
              prStateRef.current = "OPEN";
              isDraftRef.current = nextDraft;
              pendingMergeRef.current = null;
              setPrState("OPEN");
              setIsDraft(nextDraft);
              if (!mergeInFlightRef.current && !mergeUnconfirmedRef.current) {
                submittedRef.current = false;
                previousPlan = null;
                setMergeMode("idle");
                setMergeMessage({ text: "", error: false });
                setPlan(null);
                if (!nextDraft) {
                  planRefreshed = true;
                  void refreshPlan();
                } else {
                  setMergeMessage({ text: "Drafts, forks and release pull requests can't merge here.", error: false });
                }
              }
            }
            if (!reopened && nextDraft !== isDraftRef.current) {
              isDraftRef.current = nextDraft;
              setIsDraft(nextDraft);
              if (nextDraft) {
                if (!mergeInFlightRef.current && !mergeUnconfirmedRef.current) {
                  pendingMergeRef.current = null;
                  fastPollsRef.current = 0;
                  submittedRef.current = false;
                  previousPlan = null;
                  setPlan(null);
                  setMergeMode("idle");
                  setMergeMessage({ text: "Drafts, forks and release pull requests can't merge here.", error: false });
                }
                onPullClosedRef.current?.();
              } else if (!mergeInFlightRef.current && !mergeUnconfirmedRef.current && !submittedRef.current) {
                previousPlan = null;
                setMergeMessage({ text: "", error: false });
                setPlan(null);
                planRefreshed = true;
                void refreshPlan();
              }
            }
          }
          if (accepted && result.head && result.head !== expectedHead) {
            markOutdated();
            setChecks({ text: "Checks are for another revision. Reload to check again.", tone: "doubt", bar: null });
            return;
          }
          if (prStateRef.current === "OPEN" && useFast) {
            fastConfirmedOpen = true;
          }
        }
        if (busyReads && !planRefreshed && prStateRef.current === "OPEN" && !isDraftRef.current) {
          void refreshPlan();
        }
        const { total, failed, running, open } = result;
        const summary = total
          ? `${total - running} of ${total} checks finished · ${failed} failed · ${running} pending`
          : "No checks reported";
        const text = `${summary} · ${open} open review threads · Read ${new Date(result.read).toLocaleString()}`;
        lastCounts = `${text} · `;
        setChecks({
          text,
          tone: failed || open ? "doubt" : "note",
          bar: total ? { max: total, value: total - running, state: failed ? "failed" : running ? "pending" : "passed" } : null,
        });
        // If a push or live detail read occurred during the server's 10s READ_PAUSE, this read can
        // still be a pre-event cached copy. Retry boundedly with latest after the pause window.
        if (staleCopy && prStateRef.current !== "MERGED" && staleEventRetries < 2) {
          staleEventRetries++;
          retryFresh = true;
          delay = Math.max(PUSH_COOLDOWN, Math.min(READ_PAUSE_RETRY, readMs + READ_PAUSE_RETRY - Date.now()));
        } else {
          pendingEventAt = 0;
          minFreshMs = 0;
          staleEventRetries = 0;
        }
      } catch {
        if (cancelled) return;
        delay = CHECK_INTERVAL;
        lastCounts = "";
        setChecks({ text: "Checks and review threads unavailable. Check GitHub.", tone: "doubt", bar: null });
      } finally {
        reading = false;
        let nextIsFast = false;
        if (!isBusy) {
          if (readSucceeded) lastReadAt = Date.now();
          busyReads = 0;
          if (fastPollsRef.current > 0 && prStateRef.current === "OPEN") {
            if (useFast && !wasStaleCopy) fastPollsRef.current--;
            if (fastPollsRef.current > 0) {
              delay = FAST_CHECK_INTERVAL;
              nextIsFast = true;
            } else if (pendingMergeRef.current) {
              const kind = pendingMergeRef.current;
              pendingMergeRef.current = null;
              setMergeMessage({
                text: !fastConfirmedOpen
                  ? "Couldn't confirm merge status because status checks failed. Reload to check."
                  : kind === "enqueued"
                    ? "Still open after checking the merge queue. Reload to check its status."
                    : "Still open after checking. The merge may have failed — reload to check or try again.",
                error: true,
              });
            }
          }
        }
        if (cancelled || staleRef.current || document.hidden) {
          nextRead = Date.now() + delay;
        } else if (isBusy && busyReads <= 3 && (prStateRef.current === "OPEN" || lastReadAt === 0 || (prStateRef.current === "CLOSED" && wantLatest))) {
          nextRead = Date.now() + delay;
          timer = setTimeout(() => showChecks(wantLatest, useFast), delay);
        } else if (prStateRef.current === "MERGED") {
          nextRead = Date.now() + delay;
        } else if (retryFresh) {
          nextRead = Date.now() + delay;
          timer = setTimeout(() => showChecks(true, false), delay);
        } else if (prStateRef.current === "CLOSED") {
          if (pendingPush) {
            const nextLatest = pendingPushLatest;
            pendingPush = false;
            pendingPushLatest = false;
            nextRead = Math.max(Date.now(), lastStart + PUSH_COOLDOWN);
            timer = setTimeout(() => showChecks(nextLatest, false), Math.max(0, nextRead - Date.now()));
          } else {
            nextRead = Date.now() + delay;
          }
        } else if (pendingPush) {
          const nextLatest = pendingPushLatest;
          pendingPush = false;
          pendingPushLatest = false;
          nextRead = Math.max(Date.now(), lastStart + PUSH_COOLDOWN);
          timer = setTimeout(() => showChecks(nextLatest, false), Math.max(0, nextRead - Date.now()));
        } else {
          nextRead = Date.now() + delay;
          timer = setTimeout(() => showChecks(nextIsFast, nextIsFast), delay);
        }
      }
    };

    const unsubLive = subscribeLive(["ship"], (event) => {
      if (cancelled || staleRef.current || prStateRef.current === "MERGED") return;
      const closedPush = prStateRef.current === "CLOSED";
      if (event.type === "changed" && typeof event.at === "number") {
        pendingEventAt = Math.max(pendingEventAt, event.at);
        staleEventRetries = 0;
      }
      if (document.hidden) {
        missedWhileHidden = true;
        return;
      }
      if (reading) {
        pendingPush = true;
        if (closedPush) pendingPushLatest = true;
        return;
      }
      const cooldown = Math.max(0, lastStart + PUSH_COOLDOWN - Date.now());
      nextRead = Math.min(nextRead, lastStart + PUSH_COOLDOWN);
      if (closedPush && cooldown > 0) {
        clearTimeout(timer);
        timer = setTimeout(() => showChecks(true), cooldown);
      } else {
        showChecks(closedPush);
      }
    });

    const onReturn = () => {
      if (document.hidden || cancelled || staleRef.current) return;
      if (lastReadAt === 0) {
        if (reading) {
          pendingPush = true;
          pendingPushLatest = true;
        } else {
          showChecks(false, false);
        }
        return;
      }
      if (prStateRef.current === "MERGED") return;
      if (missedWhileHidden) {
        missedWhileHidden = false;
        nextRead = 0;
        const needLatest = prStateRef.current === "CLOSED";
        if (reading) {
          pendingPush = true;
          if (needLatest) pendingPushLatest = true;
        } else {
          showChecks(needLatest, false);
        }
      } else if (Date.now() - lastReadAt >= ON_RETURN) {
        if (reading) {
          pendingPush = true;
          pendingPushLatest = true;
        } else {
          showChecks(true, false);
        }
      } else if (prStateRef.current === "OPEN") {
        showChecks(false, false);
      }
    };

    pollCtrlRef.current = {
      fast: (afterMs) => {
        if (cancelled || staleRef.current || prStateRef.current !== "OPEN") return;
        fastConfirmedOpen = false;
        fastPollsRef.current = FAST_POLL_LIMIT;
        clearTimeout(timer);
        nextRead = Date.now() + afterMs;
        if (!document.hidden && !reading) {
          timer = setTimeout(() => showChecks(true, true), afterMs);
        }
      },
      stop: () => {
        fastPollsRef.current = 0;
        pendingMergeRef.current = null;
        clearTimeout(timer);
      },
    };

    document.addEventListener("visibilitychange", onReturn);
    addEventListener("pageshow", onReturn);
    addEventListener("focus", onReturn);
    showChecks(false);
    return () => {
      cancelled = true;
      unsubLive();
      clearTimeout(timer);
      pollCtrlRef.current = { fast: null, stop: null };
      document.removeEventListener("visibilitychange", onReturn);
      removeEventListener("pageshow", onReturn);
      removeEventListener("focus", onReturn);
    };
  }, [data?.name, data?.pull, markOutdated, requestMerge]);

  // Render Mermaid diagrams in a dedicated Web Worker into safe blob: images.
  useEffect(() => {
    if (!data?.report || data.report.stale || stale || !window.Worker || !reportRef.current) return;
    let cancelled = false;
    const renderDiagrams = async () => {
      const blocks = reportRef.current?.querySelectorAll("#current-report .prose pre > code.language-mermaid") ?? [];
      for (const code of [...blocks].slice(0, 6)) {
        if (cancelled) return;
        const source = code.textContent.trim();
        if (source.length > 4096 || !/^(sequenceDiagram|graph|flowchart)\b/.test(source)) continue;
        let worker;
        try {
          worker = new Worker("/diagram.js");
        } catch {
          return;
        }
        const svg = await new Promise((resolve) => {
          const timer = setTimeout(() => resolve(null), 5000);
          worker.onerror = () => {
            clearTimeout(timer);
            resolve(null);
          };
          worker.onmessage = ({ data: out }) => {
            clearTimeout(timer);
            resolve(out);
          };
          worker.postMessage({ source, dark: matchMedia("(prefers-color-scheme: dark)").matches });
        });
        worker.terminate();
        if (cancelled || !svg) continue;
        const image = new Image();
        image.alt = "Mermaid diagram. Expand the source below for text.";
        image.src = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
        try {
          await image.decode();
          if (cancelled) return;
          const pre = code.parentElement;
          if (!pre?.parentElement) continue;
          const details = document.createElement("details");
          const summary = document.createElement("summary");
          summary.textContent = "Diagram source";
          details.append(summary);
          pre.replaceWith(image, details);
          details.append(pre);
        } catch {
          // Invalid image; keep source fence.
        } finally {
          URL.revokeObjectURL(image.src);
        }
      }
    };
    renderDiagrams();
    return () => {
      cancelled = true;
    };
  }, [data?.report, stale]);

  // Progressive diff loading, tour excerpt extraction, and lazy Web Worker syntax highlighting.
  useEffect(() => {
    if (!data?.pull || !patchesRef.current) return;
    const pullInfo = data.pull;
    const pullName = data.name;
    const snapshot = JSON.stringify([pullInfo.head, pullInfo.base, Number(pullInfo.changed_files)]);
    const filesEl = patchesRef.current;
    const ctrl = diffCtrlRef.current;
    let cancelled = false;

    const addEl = (parent, tag, text = "") => {
      const el = document.createElement(tag);
      el.textContent = text;
      parent.append(el);
      return el;
    };

    const tokenize = (file) =>
      new Promise((resolve) => {
        ctrl.highlighter ??= new Worker("/syntax.js");
        const stop = () => {
          clearTimeout(timer);
          ctrl.highlighter?.terminate();
          ctrl.highlighter = null;
          resolve([]);
        };
        const timer = setTimeout(stop, 3000);
        ctrl.highlighter.onerror = stop;
        ctrl.highlighter.onmessage = ({ data: ranges }) => {
          clearTimeout(timer);
          resolve(ranges);
        };
        ctrl.highlighter.postMessage({ filename: file.filename, previous: file.previous_filename, patch: file.patch });
      });

    const paint = (code, ranges) => {
      const lines = [...code.children];
      let line, text, offset, fragment;
      const finish = () => {
        if (!line) return;
        fragment.append(text.slice(offset));
        for (const copy of ctrl.excerpts.get(line) ?? []) copy.replaceChildren(fragment.cloneNode(true));
        line.replaceChildren(fragment);
      };
      for (const [index, start, end, type] of ranges) {
        if (line !== lines[index]) {
          finish();
          line = lines[index];
          text = line.textContent;
          offset = 0;
          fragment = document.createDocumentFragment();
        }
        if (start > offset) fragment.append(text.slice(offset, start));
        addEl(fragment, "span", text.slice(start, end)).className = "token " + type;
        offset = end;
      }
      finish();
    };

    const highlight = (file, fold, code) => {
      if (file.patch.length > 100_000 || !window.Worker) return;
      const schedule = () => {
        ctrl.jobs = ctrl.jobs
          .then(async () => {
            if (cancelled) return;
            paint(code, await tokenize(file));
          })
          .catch(() => {});
      };
      if (fold.open || [...code.children].some((line) => ctrl.excerpts.has(line))) schedule();
      else fold.addEventListener("toggle", schedule, { once: true });
    };

    const illustrate = (file, fold, code) => {
      const steps = [...(reportRef.current?.querySelectorAll("#current-report .excerpt") ?? [])].filter(
        (step) => step.dataset.file === file.filename,
      );
      if (!steps.length) return;
      for (const step of steps) step.textContent = "No matching patch line available.";
      if (!code) return;
      const lines = [...code.children];
      const positions = [];
      const anchors = new Map();
      let hunk, oldLine, newLine;
      for (const [index, span] of lines.entries()) {
        const text = span.textContent;
        const header = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(text);
        if (header) {
          hunk = index;
          oldLine = Number(header[1]);
          newLine = Number(header[2]);
          continue;
        }
        if (oldLine === undefined) continue;
        if (text.startsWith("\\ ")) positions[index] = { hunk };
        if (text.startsWith(" ")) {
          positions[index] = { hunk, old: oldLine++, new: newLine++ };
          continue;
        }
        const side = text.startsWith("+") ? "new" : text.startsWith("-") ? "old" : null;
        if (!side) continue;
        const lineNum = side === "new" ? newLine++ : oldLine++;
        positions[index] = { hunk, [side]: lineNum };
        anchors.set(side + lineNum, index);
      }
      for (const step of steps) {
        const { side, line, end } = step.dataset;
        const index = anchors.get(side + line);
        if (index === undefined) continue;
        const span = lines[index];
        let first = index;
        let last = index;
        if (end) {
          while (positions[last]?.hunk === positions[index].hunk && positions[last][side] !== Number(end)) last++;
          if (positions[last]?.hunk !== positions[index].hunk) continue;
        } else {
          while (first > 0 && first > index - 5 && !lines[first - 1].classList.contains("hunk")) first--;
          while (last + 1 < lines.length && last < index + 5 && !lines[last + 1].classList.contains("hunk")) last++;
        }
        step.replaceChildren();
        const excerpt = addEl(step, "pre");
        for (let i = first; i <= last; i++) {
          const lineNum = positions[i]?.[side];
          if (end && lineNum === undefined) continue;
          const copy = lines[i].cloneNode(true);
          if (lineNum !== undefined) copy.dataset.number = lineNum;
          if (!ctrl.excerpts.has(lines[i])) ctrl.excerpts.set(lines[i], []);
          ctrl.excerpts.get(lines[i]).push(copy);
          if (i === index) copy.classList.add("focus-line");
          excerpt.append(copy);
        }
        const notes = step.parentElement.querySelectorAll(".tour-note");
        notes.forEach((note, n) => {
          const button = note.querySelector("button");
          const { start, end: noteEnd } = note.dataset;
          const marked = [...excerpt.children].filter((row) => {
            const at = Number(row.dataset.number);
            return at >= Number(start) && at <= Number(noteEnd);
          });
          if (!marked.length) return;
          const row = marked[0];
          row.dataset.notes = [row.dataset.notes, n + 1].filter(Boolean).join(",");
          button.disabled = false;
          const focus = () => {
            for (const l of excerpt.children) l.classList.toggle("annotated", marked.includes(l));
          };
          button.onfocus = button.onmouseenter = focus;
          button.onclick = () => {
            focus();
            row.scrollIntoView({ block: "nearest" });
          };
        });
        addEl(step, "button", "See in full diff").onclick = () => {
          fold.open = true;
          fold.querySelector("summary").focus({ preventScroll: true });
          span.scrollIntoView({ block: "center" });
        };
      }
    };

    const loadPage = async () => {
      if (ctrl.loading) return;
      ctrl.loading = true;
      setDiffStatus((prev) => ({ ...prev, text: "Loading changes…", more: false, retry: false }));
      try {
        const response = await fetch("/diff", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ pull: pullName, page: ctrl.page }),
          signal: AbortSignal.timeout(60_000),
        });
        const payload = await response.json();
        if (cancelled) return;
        if (!response.ok) throw new Error(payload.error);
        const key = JSON.stringify([payload.head, payload.base, payload.total]);
        if (snapshot !== key) {
          markOutdated();
          setDiffStatus({
            text: "The pull request changed. Reload the page to see the new revision.",
            tone: "doubt",
            loaded: filesEl.childElementCount,
            more: false,
            retry: false,
          });
          return;
        }
        for (const file of payload.files) {
          const fold = addEl(filesEl, "details");
          const path = file.previous_filename ? `${file.previous_filename} → ${file.filename}` : file.filename;
          const summary = addEl(fold, "summary");
          addEl(summary, "span", path).className = "diff-filename";
          const stats = addEl(summary, "span");
          stats.className = "diff-file-meta";
          addEl(stats, "span", file.status).className = "meta";
          addEl(stats, "span", `+${file.additions}`).className = "stat-add";
          addEl(stats, "span", `−${file.deletions}`).className = "stat-del";
          fold.open = filesEl.childElementCount === 1 && !LOCKFILE.test(file.filename);
          if (!file.patch) {
            illustrate(file, fold);
            addEl(fold, "p", "GitHub supplied no text patch for this file.");
            continue;
          }
          const code = addEl(fold, "pre");
          let plus = 0;
          let minus = 0;
          for (const line of file.patch.split("\n")) {
            const span = addEl(code, "span", line + "\n");
            if (line.startsWith("+")) {
              span.className = "addition";
              plus++;
            } else if (line.startsWith("-")) {
              span.className = "deletion";
              minus++;
            } else if (line.startsWith("@@")) {
              span.className = "hunk";
            }
          }
          illustrate(file, fold, code);
          highlight(file, fold, code);
          if (plus !== file.additions || minus !== file.deletions) {
            addEl(fold, "p", "The patch looks incomplete. Check Files on GitHub.");
          }
        }
        if (!payload.more) {
          for (const step of reportRef.current?.querySelectorAll("#current-report .excerpt") ?? []) {
            if (!step.childElementCount) step.textContent = "No matching patch line available.";
          }
        }
        ctrl.page++;
        const loaded = filesEl.childElementCount;
        let text = payload.total ? `${loaded} of ${payload.total} files` : "No changed files.";
        if (!payload.more && loaded < payload.total) text += " · GitHub limited the file list.";
        setDiffStatus({ text, tone: "note", loaded, more: Boolean(payload.more), retry: false });
      } catch (error) {
        if (cancelled) return;
        setDiffStatus((prev) => ({
          ...prev,
          text: `Couldn't load changes. ${error.message}`,
          tone: "note",
          more: false,
          retry: true,
        }));
      } finally {
        ctrl.loading = false;
      }
    };

    ctrl.load = loadPage;
    loadPage();

    return () => {
      cancelled = true;
      ctrl.loading = false;
      ctrl.highlighter?.terminate();
      ctrl.highlighter = null;
    };
  }, [data?.name, data?.pull, markOutdated, requestMerge]);

  // Focus cancel button when entering merge confirmation.
  useEffect(() => {
    if (mergeMode === "confirm-now" || mergeMode === "confirm-auto") {
      cancelBtnRefs.current[mergeSource]?.focus({ preventScroll: true });
    }
  }, [mergeMode, mergeSource]);

  const startMerge = (mode, slot) => {
    setMergeSource(slot);
    setMergeMode(mode);
  };

  const cancelMerge = (slot) => {
    setMergeMode("idle");
    requestAnimationFrame(() => mergeBtnRefs.current[slot]?.focus({ preventScroll: true }));
  };

  const executeMerge = async (action) => {
    if (staleRef.current || submittedRef.current || prStateRef.current !== "OPEN" || isDraftRef.current || action !== mergeAction(plan)) return;
    submittedRef.current = true;
    mergeInFlightRef.current = true;
    mergeUnconfirmedRef.current = false;
    setMergeMode("submitted");
    setMergeMessage({ text: "Sending request to GitHub…", error: false });
    try {
      const result = await requestMerge(action, plan.revision);
      const mergedNow = result.status === "merged" || result.message === "Merged.";
      if (mergedNow && prStateRef.current !== "MERGED") onPullClosedRef.current?.();
      if (!mountedRef.current || prStateRef.current === "MERGED") return;
      if (!mergedNow && prStateRef.current !== "OPEN") return;
      setMergeMessage({ text: result.message, error: false });
      if (mergedNow) {
        prStateRef.current = "MERGED";
        setPrState("MERGED");
        pollCtrlRef.current.stop?.();
      } else if (result.status === "pending" || result.status === "enqueued") {
        pendingMergeRef.current = result.status;
        pollCtrlRef.current.fast?.(5_000);
      } else if (result.status === "auto") {
        setPlan((prev) => (prev ? { ...prev, automatic: true } : prev));
      }
    } catch (error) {
      mergeUnconfirmedRef.current = true;
      if (!mountedRef.current || prStateRef.current !== "OPEN") return;
      setMergeMessage({ text: `Result unconfirmed. ${error.message} Reload to check.`, error: true });
    } finally {
      mergeInFlightRef.current = false;
    }
  };

  const toggleExpandAll = () => {
    const details = [...(patchesRef.current?.querySelectorAll("details") ?? [])];
    if (!details.length) return;
    const nextOpen = !allExpanded;
    for (const fold of details) {
      if (fold.open !== nextOpen) {
        fold.open = nextOpen;
        if (nextOpen) fold.dispatchEvent(new Event("toggle"));
      }
    }
    setAllExpanded(nextOpen);
  };

  const handleBack = (e) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    e.preventDefault();
    onBack();
  };

  const handleStackClick = (targetRepo, targetNum) => (e) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    e.preventDefault();
    onOpenPull(targetRepo, targetNum);
  };

  const reportIsStale = Boolean(stale || data?.report?.stale);
  const scope = plan?.stack ? ` stack (${plan.members.length})` : "";
  const confirmList = plan?.members?.map((p) => `#${p.number} at ${p.head.slice(0, 8)}`).join(", ") ?? "";

  return (
    <div class="ship-detail">
      <div class="ship-crumb">
        <a class="btn ghost" href="/#ship" onClick={handleBack}>
          <IconArrowLeft size={14} />
          <span>Ship</span>
        </a>
        <span class="repo-id">{name}</span>
        <a
          class="btn ghost github"
          href={data?.url ?? `https://github.com/${repo}/pull/${number}`}
          target="_blank"
          rel="noopener noreferrer"
          aria-label={`Open ${name} on GitHub in a new tab`}
        >
          <IconGitHub size={15} />
          <span>GitHub</span>
          <IconExternal size={12} />
        </a>
      </div>

      {loading && !data ? (
        <p class="empty">Loading pull request…</p>
      ) : data?.error ? (
        <div class="doubt" role="alert">
          <div class="doubt-head">
            <IconAlertTriangle size={16} />
            <b>Couldn&apos;t read this pull request</b>
          </div>
          <p>{data.error}</p>
        </div>
      ) : data?.pull ? (
        <div class="change">
          <section class="pr-card">
            <h1>{data.pull.title}</h1>
            <div class="links">
              {prState === "MERGED" && (
                <span class="pr-state merged">
                  <IconGitMerge size={13} />
                  <span>Merged</span>
                </span>
              )}
              {prState === "CLOSED" && (
                <span class="pr-state closed">
                  <span>Closed</span>
                </span>
              )}
              {prState === "OPEN" && isDraft && (
                <span class="pr-state draft">
                  <span>Draft</span>
                </span>
              )}
              <span class="diff-stat pr-stat">
                <span class="stat-add">+{num(data.pull.additions)}</span>{" "}
                <span class="stat-del">−{num(data.pull.deletions)}</span>
              </span>
              <span class="meta sha-chip" title={`${data.pull.base} → ${data.pull.head}`}>
                Base <code>{data.pull.base.slice(0, 8)}</code> · Head <code>{data.pull.head.slice(0, 8)}</code>
              </span>
              {data.report && (
                <a class="pill" href="#report">
                  <IconFileText size={13} />
                  <span>{reportIsStale ? "Outdated report" : "Agent report"}</span>
                </a>
              )}
              <a class="pill" href="#files">
                <span>Files changed ({num(data.pull.changed_files)})</span>
              </a>
            </div>

            <MergePanel
              id="merge"
              dataId={data.pull.node_id}
              slot="top"
              repo={repo}
              number={number}
              plan={plan}
              stale={stale}
              prState={prState}
              isDraft={isDraft}
              mergeMode={mergeMode}
              mergeMessage={mergeMessage}
              scope={scope}
              confirmList={confirmList}
              mergeBtnRef={(el) => {
                mergeBtnRefs.current.top = el;
              }}
              cancelBtnRef={(el) => {
                cancelBtnRefs.current.top = el;
              }}
              onStartMerge={startMerge}
              onConfirmMerge={executeMerge}
              onCancelMerge={cancelMerge}
              onStackClick={handleStackClick}
            />

            <p id="checks" class={checks.tone} role="status">
              <span>{checks.text}</span>
              {checks.bar && (
                <progress
                  max={checks.bar.max}
                  value={checks.bar.value}
                  class={checks.bar.state}
                  aria-label="Checks finished"
                />
              )}
            </p>
          </section>

          {data.report && (
            <article id="report" ref={reportRef}>
              <div class="report-header">
                <h2>
                  <IconFileText size={14} />
                  <span>Local agent report</span>
                </h2>
                {!reportIsStale && (
                  <span class="meta">Submitted {data.report.submitted}</span>
                )}
              </div>
              {reportIsStale ? (
                <details class="doubt">
                  <summary>
                    Outdated report · {stale ? "The pull request changed" : "The head or base changed"}
                  </summary>
                  <ReportBody report={data.report} stale={true} />
                </details>
              ) : (
                <div id="current-report">
                  <ReportBody report={data.report} stale={false} />
                </div>
              )}
            </article>
          )}

          <div
            class="diff"
            id="files"
            data-pull={data.name}
            data-head={data.pull.head}
            data-base={data.pull.base}
            data-total={data.pull.changed_files}
          >
            <div class="diff-header">
              <h2>Files changed</h2>
              <div class="diff-tools">
                <a class="btn ghost" href={`${data.url}/files`} target="_blank" rel="noopener noreferrer">
                  <span>Files on GitHub</span>
                  <IconExternal size={13} />
                </a>
                {diffStatus.loaded > 1 && (
                  <button type="button" class="btn ghost" id="toggle-all-files" onClick={toggleExpandAll}>
                    <IconChevronsUpDown size={14} />
                    <span>{allExpanded ? "Collapse all" : "Expand all"}</span>
                  </button>
                )}
              </div>
            </div>
            <div id="patches" ref={patchesRef} />
            <p class={diffStatus.tone} role="status">{diffStatus.text}</p>
            {(diffStatus.more || diffStatus.retry) && (
              <button type="button" class="btn" id="load-more-files" onClick={() => diffCtrlRef.current.load?.()}>
                {diffStatus.retry ? "Try again" : "Load more files"}
              </button>
            )}
          </div>

          {(plan || mergeMessage.text) && (
            <section id="merge-bottom" class="pr-card pr-card-bottom">
              <MergePanel
                slot="bottom"
                repo={repo}
                number={number}
                plan={plan}
                stale={stale}
                prState={prState}
                isDraft={isDraft}
                mergeMode={mergeMode}
                mergeMessage={mergeMessage}
                scope={scope}
                confirmList={confirmList}
                mergeBtnRef={(el) => {
                  mergeBtnRefs.current.bottom = el;
                }}
                cancelBtnRef={(el) => {
                  cancelBtnRefs.current.bottom = el;
                }}
                onStartMerge={startMerge}
                onConfirmMerge={executeMerge}
                onCancelMerge={cancelMerge}
                onStackClick={handleStackClick}
              />
            </section>
          )}
        </div>
      ) : null}
    </div>
  );
}
