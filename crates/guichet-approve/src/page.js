"use strict";

const status = document.getElementById("status");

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
  const answer = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(answer.error || `the program answered ${response.status}`);
  return answer;
}

const withBytes = (list) => (list || []).map((c) => ({ ...c, id: toBytes(c.id) }));

async function confirmTargets(button) {
  const { action } = button.dataset;
  const targets = JSON.parse(button.dataset.targets);
  const { id, options } = await send("/api/confirm/start", { action, targets });
  const publicKey = {
    ...options.publicKey,
    challenge: toBytes(options.publicKey.challenge),
    allowCredentials: withBytes(options.publicKey.allowCredentials),
  };
  const credential = await navigator.credentials.get({ publicKey });
  status.textContent = "Telling GitHub…";
  const { response } = credential;
  const { outcomes } = await send("/api/confirm/finish", {
    id,
    targets,
    credential: {
      id: credential.id,
      rawId: toText(credential.rawId),
      type: credential.type,
      response: {
        authenticatorData: toText(response.authenticatorData),
        clientDataJSON: toText(response.clientDataJSON),
        signature: toText(response.signature),
        userHandle: response.userHandle ? toText(response.userHandle) : null,
      },
    },
  });
  const list = document.getElementById("outcomes");
  for (const outcome of outcomes) {
    const item = document.createElement("li");
    item.className = outcome.done ? "good" : "bad";
    const commit = outcome.commit.slice(0, 10);
    item.textContent = `${outcome.repository} #${outcome.number} (${commit}): ${outcome.message}`;
    list.append(item);
  }
  const failed = outcomes.filter((outcome) => !outcome.done).length;
  status.textContent = failed ? `${failed} of ${outcomes.length} didn't work.` : "Done.";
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
  status.textContent = `Added "${name}".`;
}

// Each confirmation works once, so the button comes back only after a failure.
async function run(button, action) {
  button.disabled = true;
  status.className = "";
  status.textContent = "Waiting for your passkey…";
  try {
    await action();
  } catch (error) {
    status.className = "bad";
    status.textContent = `It didn't work: ${error.message}`;
    button.disabled = false;
  }
}

const button = document.getElementById("confirm");
if (button) button.addEventListener("click", () => run(button, () => confirmTargets(button)));

const form = document.getElementById("add");
if (form) {
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const code = document.getElementById("code").value;
    run(form.querySelector("button"), () => addPasskey(code));
  });
}
