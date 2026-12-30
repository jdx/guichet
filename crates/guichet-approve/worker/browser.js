(function browser() {
  const select = (selector) => document.querySelector(selector);
  const status = select("[role=status]");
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
  const previews = document.getElementById("previews");
  if (!previews) return;

  function add(parent, tag, text) {
    const element = document.createElement(tag);
    element.textContent = text;
    parent.append(element);
    return element;
  }
  async function send(action, body) {
    const response = await fetch("/api/preview/" + action, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
    });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error || "Cannot check this preview.");
    return result;
  }
  add(previews, "h2", "Release previews");
  add(previews, "p", "Review the run and commit on GitHub. Confirmation lets the release-preview job continue. Nothing is published.");
  const refresh = add(previews, "button", "Check waiting runs");
  const list = add(previews, "div", "");
  refresh.onclick = async () => {
    list.replaceChildren();
    refresh.disabled = true;
    status.textContent = "Checking GitHub…";
    try {
      const { waiting } = await send("list", {});
      status.textContent = waiting.length ? "" : "No recent previews waiting on main.";
      for (const target of waiting) {
        const row = add(list, "article", "");
        const repo = "https://github.com/" + target.repository;
        const run = add(row, "a", target.repository + " · run " + target.run);
        run.href = repo + "/actions/runs/" + target.run;
        const commit = add(add(row, "p", "main · "), "a", target.commit);
        commit.href = repo + "/commit/" + target.commit;
        const button = add(row, "button", "Confirm preview with a passkey");
        button.className = "primary";
        button.onclick = async () => {
          list.inert = refresh.disabled = true;
          status.textContent = "Verifying the preview…";
          let sent = false;
          try {
            const { id, options } = await send("start", { target });
            const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(options.publicKey);
            const key = await navigator.credentials.get({ publicKey });
            sent = true;
            const result = await send("finish", { target, id, credential: key.toJSON() });
            if (!result.approved) throw new Error();
            button.disabled = true;
            status.textContent = "Confirmed preview run " + target.run + ".";
          } catch (error) {
            status.textContent = sent ? "Confirmation uncertain. Check the run on GitHub." : error.message;
          } finally {
            list.inert = refresh.disabled = false;
          }
        };
      }
    } catch {
      status.textContent = "Cannot list previews. Check the preview App and repository settings.";
    } finally {
      refresh.disabled = false;
    }
  };
})();
