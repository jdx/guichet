// Enrollment. The list and the confirmation are in `crates/guichet-approval`.
// Keep browser code independent of helpers injected into the Worker bundle.
export { default as script } from "./browser.js" with { type: "text" };
export { default as style } from "./page.css" with { type: "text" };

export const page = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Guichet Approvals</title><link rel="stylesheet" href="/enroll.css"><script src="/enroll.js" defer></script></head>
<body>
<header><a href="/">Guichet approvals</a></header>
<main>
<noscript>Enable JavaScript to use passkeys.</noscript>
<section>
  <h1>Enroll this device</h1>
  <p>Use a passkey to approve commits. You’ll need this browser and a terminal on a trusted computer.</p>
  <ol>
    <li id="start">
      <h2>Start in your terminal</h2>
      <p>Run this command and open the private link it prints. Finish all three steps within two minutes.</p>
      <div class="row command"><code id="command"></code><button id="copy-command">Copy command</button></div>
      <details id="manual"><summary>Already have a link or options?</summary>
        <label for="options">Paste the link or JSON from your own terminal</label>
        <textarea id="options" rows="3" spellcheck="false" autocomplete="off"></textarea>
      </details>
    </li>
    <li id="register">
      <h2>Create a passkey</h2>
      <p id="hint">Open the link from your terminal to enable this step.</p>
      <p>Your password manager may replace the passkey for this site. Finish setup before using the new one.</p>
      <button class="primary" id="create" disabled>Create passkey</button>
    </li>
    <li id="finish">
      <h2>Return to your terminal</h2>
      <p>Choose Copy response, paste it into the waiting terminal and press Enter. The paste is hidden, even over SSH. The command verifies it locally and prints the value for the Worker’s <code>PASSKEY</code> secret.</p>
      <div id="result" hidden>
        <div class="row"><button id="copy-response" class="primary">Copy response</button>
          <a href="/enroll">Start over</a></div>
        <details id="fallback"><summary>Copy manually</summary>
          <label for="response">Passkey response</label><textarea id="response" rows="3" readonly></textarea>
        </details>
      </div>
    </li>
  </ol>
</section>
<p role="status"></p></main></body></html>`;

export { default as previewScript } from "./preview.js" with { type: "text" };
export const previewPage = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Release previews · Guichet</title><link rel="stylesheet" href="/enroll.css"><script src="/preview.js" defer></script></head>
<body>
<header><a href="/">Guichet approvals</a></header>
<main>
<noscript>Enable JavaScript to use passkeys.</noscript>
<div id="previews"></div>
<p role="status"></p>
</main></body></html>`;
