(function previewsPage() {
  const status = document.querySelector("[role=status]");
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
    if (!response.ok) {
      const error = new Error(result.error || "Cannot check this preview.");
      error.refused = response.status === 422;
      throw error;
    }
    return result;
  }
  add(previews, "h1", "Release previews");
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
            status.textContent = sent && !error.refused ? "Confirmation uncertain. Check the run on GitHub." : error.message;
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
