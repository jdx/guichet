(async function browser() {
  const select = (selector) => document.querySelector(selector);
  const status = select("[role=status]");
  async function send(path, data) {
    const response = await fetch(path, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(data),
    });
    if (!response.ok && path === "/start" && response.status === 403 &&
        response.headers.get("content-type")?.startsWith("application/json")) {
      const { stage } = await response.json();
      const messages = {
        link: "Use a GitHub pull request URL ending in /pull/123.",
        repository: "Check the repository name and numeric ID in REPOSITORIES.",
        key: "Cannot sign in to GitHub. Check the APP_KEY format (base64 PKCS#8 DER).",
        installation: "Cannot find the GitHub App installation. Check APP_ID, APP_KEY and repository access.",
        token: "Cannot get a GitHub token. Check the repository ID and App permissions.",
        read: "Cannot read this pull request. Check the URL and GitHub App access.",
        eligibility: "Use an open, unstacked PR into the default branch. Check the repository ID.",
        passkey: "Cannot load the registered passkey. Check the PASSKEY secret.",
        challenge: "Cannot prepare a passkey challenge. Try again.",
      };
      if (Object.hasOwn(messages, stage)) status.textContent = messages[stage];
    }
    if (!response.ok) throw new Error();
    return response.json();
  }
  if (location.pathname === "/enroll") {
    select("section").hidden = false;
    const command = select("#command");
    const input = select("#options");
    const create = select("#create");
    const response = select("#response");
    const hint = select("#hint");
    const steps = [select("#start"), select("#register"), select("#finish")];
    function step(current) {
      steps.forEach((item, index) => {
        item.classList.toggle("done", index < current);
        if (index === current) item.setAttribute("aria-current", "step");
        else item.removeAttribute("aria-current");
      });
    }
    function copy(button, field) {
      const label = button.textContent;
      button.onclick = async () => {
        try {
          await navigator.clipboard.writeText(field.value || field.textContent);
          button.textContent = "Copied";
          setTimeout(() => { button.textContent = label; }, 2000);
        } catch {
          if (field === response) {
            select("#fallback").open = true;
            response.select();
          } else {
            window.getSelection().selectAllChildren(command);
          }
          status.textContent = "Copy the selected text manually.";
        }
      };
    }
    command.textContent = "guichet-approve enroll-worker " + location.origin;
    copy(select("#copy-command"), command);
    copy(select("#copy-response"), response);
    let publicKey;
    function prepare(value) {
      publicKey = null;
      create.disabled = true;
      step(0);
      if (!value) {
        hint.textContent = "Open the link from your terminal to enable this step.";
        return;
      }
      if (!window.PublicKeyCredential?.parseCreationOptionsFromJSON) {
        hint.textContent = "Use a current browser with passkey support.";
        return;
      }
      try {
        if (!value.startsWith("{")) {
          const link = new URL(value);
          if (link.origin !== location.origin || link.pathname !== "/enroll") throw new Error();
          value = new URLSearchParams(link.hash.slice(1)).get("options");
        }
        publicKey = PublicKeyCredential.parseCreationOptionsFromJSON(JSON.parse(value).publicKey);
        create.disabled = false;
        step(1);
        hint.textContent = "Continue only if you started this request in your own terminal.";
      } catch {
        hint.textContent = "Invalid enrollment request. Paste the complete link or run the command again.";
        select("#manual").open = true;
      }
    }
    const link = location.hash ? location.href : "";
    if (link) history.replaceState(null, "", "/enroll");
    prepare(link);
    // Opening the terminal link in this same tab only changes the fragment.
    // Start fresh so a previous response can never accompany new options.
    window.onhashchange = () => location.reload();
    input.oninput = () => prepare(input.value.trim());
    create.onclick = async () => {
      create.disabled = input.disabled = true;
      status.textContent = "";
      try {
        const key = await navigator.credentials.create({ publicKey });
        response.value = JSON.stringify(key.toJSON());
        input.value = "";
        select("#manual").open = false;
        select("#manual").hidden = true;
        create.hidden = true;
        hint.textContent = "Passkey created. Finish in your terminal to verify it.";
        step(2);
        select("#result").hidden = false;
        select("#copy-response").focus();
      } catch {
        create.disabled = input.disabled = false;
        hint.textContent = "Could not create the passkey. Try again or restart the command if it expired.";
      }
    };
    return;
  }
  select("form").hidden = false;
  const links = new URL(location.href).searchParams.getAll("pr");
  if (!links.length) return;
  try {
    if (links.length !== 1) throw new Error();
    select("#url").value = links[0];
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
    status.textContent ||= "Could not start the review. Check your sign-in and Worker configuration.";
  }
})();
