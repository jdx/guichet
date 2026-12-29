export const page = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Guichet approvals</title><script src="/page.js" defer></script></head>
<body><main><h1>Guichet approvals</h1>
<form action="/confirm" hidden><label>GitHub pull request URL <input type="url" name="pr" required></label>
<button>Review</button></form>
<section hidden><h2>Enroll this device</h2>
<label>Options from guichet-approve <textarea id="options"></textarea></label>
<button id="create">Create passkey</button>
<label>Copy the response to the terminal <textarea id="response" readonly></textarea></label></section>
<article hidden><h2><a id="pr"></a></h2>
<p>Check the <a id="diff">exact changes</a> on GitHub before approving.</p>
<p>Commit <code id="commit"></code></p><button id="approve">Approve this commit with a passkey</button></article>
<p role="status"></p></main></body></html>`;

// Served as an external script so the page needs no inline script permission.
export const script = "(" + browser.toString() + ")()";

async function browser() {
  const select = (selector) => document.querySelector(selector);
  const status = select("[role=status]");
  async function send(path, data) {
    const response = await fetch(path, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(data),
    });
    if (!response.ok) throw new Error();
    return response.json();
  }
  if (location.pathname === "/enroll") {
    select("section").hidden = false;
    select("#create").onclick = async () => {
      try {
        const options = JSON.parse(select("#options").value);
        const publicKey = PublicKeyCredential.parseCreationOptionsFromJSON(options.publicKey);
        const key = await navigator.credentials.create({ publicKey });
        select("#response").value = JSON.stringify(key.toJSON());
        status.textContent = "Return the response to the computer that started enrollment.";
      } catch {
        status.textContent = "Could not create a passkey. Start enrollment again.";
      }
    };
    return;
  }
  select("form").hidden = false;
  const links = new URL(location.href).searchParams.getAll("pr");
  if (!links.length) return;
  try {
    if (links.length !== 1) throw new Error();
    const { id, options, target } = await send("/start", { pr: links[0] });
    const repo = "https://github.com/" + target.repository;
    select("#pr").href = repo + "/pull/" + target.number;
    select("#pr").textContent = target.repository + " #" + target.number;
    select("#commit").textContent = target.commit;
    select("#diff").href = repo + "/compare/" + target.base + "..." + target.commit;
    select("article").hidden = false;
    select("#approve").onclick = async () => {
      select("#approve").disabled = true;
      try {
        const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(options.publicKey);
        const key = await navigator.credentials.get({ publicKey });
        await send("/finish", { id, target, credential: key.toJSON() });
        status.textContent = "Approved this commit.";
      } catch {
        status.textContent = "Approval unconfirmed. Check GitHub before reloading.";
      }
    };
  } catch {
    status.textContent = "Cannot review this link. Use one open, unstacked PR into the default branch.";
  }
}
