import { Refused, bar, chosen, confirm, follow, result } from "./choice.js";

function toBytes(text) {
  const binary = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0));
}

function toText(buffer) {
  const binary = String.fromCharCode(...new Uint8Array(buffer));
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function send(path, body) {
  const response = await fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  if (response.ok) return response.json();
  const answer = await response.json().catch(() => ({}));
  const message = answer.error || `the program answered ${response.status}`;
  throw response.status < 500 ? new Refused(message) : new Error(message);
}

const withBytes = (list) => (list || []).map((c) => ({ ...c, id: toBytes(c.id) }));

/** Make an element. Text is only ever text. */
function make(name, className, ...content) {
  const element = document.createElement(name);
  if (className) element.className = className;
  element.append(...content);
  return element;
}

// The bar at the bottom of the page, or next to the form.
const said = document.getElementById("said");
const boxes = [...document.querySelectorAll("input[data-target]")];
const buttons = [...document.querySelectorAll("button[data-action]")];
const approveTicked = document.querySelector("button[data-max]");

function count() {
  if (!approveTicked) return;
  const { text, button, possible } = bar(boxes, Number(approveTicked.dataset.max));
  said.textContent = text;
  approveTicked.textContent = button;
  approveTicked.disabled = !possible;
}

/** While a passkey is asked for, nothing else can be changed or started. */
function freeze(frozen) {
  for (const element of [...boxes, ...buttons]) element.disabled = frozen;
}

function say(text, bad = false) {
  said.className = bad ? "bad" : "meta";
  said.textContent = text;
}

async function askForPasskey(options) {
  const publicKey = {
    ...options.publicKey,
    challenge: toBytes(options.publicKey.challenge),
    allowCredentials: withBytes(options.publicKey.allowCredentials),
  };
  const credential = await navigator.credentials.get({ publicKey });
  say("Telling GitHub…");
  const { response } = credential;
  return {
    id: credential.id,
    rawId: toText(credential.rawId),
    type: credential.type,
    response: {
      authenticatorData: toText(response.authenticatorData),
      clientDataJSON: toText(response.clientDataJSON),
      signature: toText(response.signature),
      userHandle: response.userHandle ? toText(response.userHandle) : null,
    },
  };
}

/** Why nothing was changed. The program says that itself, but a browser doesn't. */
function whyNot(error) {
  // Browsers say this if it was closed, took too long or no passkey fits.
  const closed = error.name === "NotAllowedError";
  const why = closed ? "No passkey confirmed it" : `It didn't work: ${error.message}`;
  return `${why.replace(/\W*nothing was changed$/i, "")}. Nothing was changed.`;
}

function section(title, rows) {
  return rows.length ? [make("section", "", make("h2", "", title), ...rows)] : [];
}

function row(name, ...lines) {
  return make("div", "result", make("span", "what", name), ...lines);
}

/** Replace the page with what happened, what didn't, and what was left out. */
function show(action, outcomes, left, leftTitle) {
  const { title, done, unclear, failed } = result(action, outcomes);
  const approving = action === "approve";
  const again = (outcome, text) => {
    const link = make("a", "", text);
    const pull = `https://github.com/${outcome.repository}/pull/${outcome.number}`;
    link.href = `/confirm?${approving ? "" : "action=withdraw&"}pr=${pull}`;
    return make("span", "", link);
  };
  const name = (o) => `${o.repository} #${o.number}`;
  const plain = approving ? "Approved" : "Approval withdrawn";
  const list = {
    done: done.map((o) =>
      row(
        name(o),
        make("span", "meta", `commit ${o.commit.slice(0, 10)}`),
        ...(o.message === plain ? [] : [make("span", "careful", o.message)]),
      ),
    ),
    unclear: unclear.map((o) =>
      row(name(o), make("span", "careful", o.message), again(o, "Check again")),
    ),
    failed: failed.map((o) =>
      row(name(o), make("span", "bad", o.message), again(o, "Look at it again")),
    ),
  };
  const next = approving
    ? "GitHub merges each one when its CI passes, if auto-merge is on. A new commit needs a new approval."
    : "GitHub doesn't merge what needs these until you approve it again.";
  const heading = make("h1", "", title);
  heading.tabIndex = -1;
  document.querySelector("main").replaceChildren(
    heading,
    ...(done.length ? [make("p", "", next)] : []),
    document.getElementById("after").content.cloneNode(true),
    ...section(approving ? "Not approved" : "Not withdrawn", list.failed),
    ...section("Not known", list.unclear),
    ...section(approving ? "Approved" : "Withdrawn", list.done),
    ...section(leftTitle, left.map(([what, why]) => row(what, make("span", "meta", why)))),
  );
  // The style hides this already, except in older browsers.
document.querySelector(".reading")?.remove();
document.title = `${title} · guichet approvals`;
  scrollTo(0, 0);
  heading.focus();
}

/** Approve or withdraw what a button is for: its own list, or whatever is ticked. */
async function run(button) {
  const { action } = button.dataset;
  const own = button.dataset.targets;
  const targets = own ? JSON.parse(own) : chosen(boxes);
  const sent = new Set(targets.map((t) => `${t.repository}#${t.number}`));
  const left = boxes.filter((box) => !sent.has(box.id)).map(({ dataset: { name, risks } }) => {
    const ordinary = own ? "It still waits for your approval" : "You didn't tick it";
    return [name, risks ? `Changes ${risks}` : ordinary];
  });
  for (const one of document.querySelectorAll("[data-left]")) {
    left.push([one.dataset.left, "It couldn't be included"]);
  }
  freeze(true);
  say("Waiting for your passkey…");
  try {
    const outcomes = await confirm(action, targets, send, askForPasskey);
    show(action, outcomes, left, own ? "Not included" : "You left out");
  } catch (error) {
    freeze(false);
    count();
    say(whyNot(error), true);
  }
}

async function addPasskey(code) {
  const { id, options } = await send("/api/passkeys/start", { code });
  const publicKey = {
    ...options.publicKey,
    challenge: toBytes(options.publicKey.challenge),
    user: { ...options.publicKey.user, id: toBytes(options.publicKey.user.id) },
    excludeCredentials: withBytes(options.publicKey.excludeCredentials),
  };
  const credential = await navigator.credentials.create({ publicKey });
  const { response } = credential;
  const { name } = await send("/api/passkeys/finish", {
    id,
    credential: {
      id: credential.id,
      rawId: toText(credential.rawId),
      type: credential.type,
      response: {
        attestationObject: toText(response.attestationObject),
        clientDataJSON: toText(response.clientDataJSON),
      },
    },
  });
  return name;
}

document.title = `${document.querySelector("main h1").textContent} · guichet approvals`;

for (const box of boxes) {
  box.addEventListener("change", () => {
    follow(boxes, box);
    say("");
    count();
  });
}
for (const button of buttons) button.addEventListener("click", () => run(button));
count();

const form = document.getElementById("add");
form?.addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = form.querySelector("button");
  button.disabled = true;
  say("Waiting for your passkey…");
  try {
    say(`Added “${await addPasskey(document.getElementById("code").value)}”. `);
    const list = make("a", "", "Go to the list");
    list.href = "/";
    said.append(list);
  } catch (error) {
    say(`It didn't work: ${error.message}`, true);
    button.disabled = false;
  }
});
