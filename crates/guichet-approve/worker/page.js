// Keep browser code independent of helpers injected into the Worker bundle.
export { default as script } from "./browser.js" with { type: "text" };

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
