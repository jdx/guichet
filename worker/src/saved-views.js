// Saved filters stay on this browser. Never follow a stored URL.
const prefix = "guichet.activity.v1.";
const list = document.querySelector("#saved-views");
const editor = document.querySelector("#save-view");
const feedback = document.querySelector("#view-feedback");
const filters = document.querySelector(".filters");

function query(values) {
  const result = new URLSearchParams();
  for (const field of ["owner", "search", "unread", "kind", "state", "since", "repository", "author", "label", "assignee", "bot"]) {
    const value = values.get(field)?.trim();
    if (value && !(value === "all" && (field === "kind" || field === "state" || field === "bot"))) result.set(field, value);
  }
  return result.toString();
}

function render() {
  list.replaceChildren();
  for (const key of Object.keys(localStorage).filter((k) => k.startsWith(prefix)).sort()) {
    const name = key.slice(prefix.length);
    const row = document.createElement("span");
    const link = document.createElement("a");
    link.textContent = name;
    link.href = "/activity?" + query(new URLSearchParams(localStorage.getItem(key)));
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = "×";
    remove.setAttribute("aria-label", "Remove view " + name);
    remove.onclick = () => {
      try {
        localStorage.removeItem(key);
        render();
        feedback.textContent = "Removed “" + name + "”.";
        document.querySelector("#view-name").focus();
      } catch {
        feedback.textContent = "Could not remove this view.";
      }
    };
    row.append(link, remove);
    list.append(row);
  }
}

try {
  render();
  editor.hidden = false;
  editor.onsubmit = (event) => {
    event.preventDefault();
    const name = document.querySelector("#view-name").value.trim();
    if (!name) {
      feedback.textContent = "Enter a name for the view.";
      return;
    }
    if (!filters.reportValidity()) return;
    const data = new FormData(filters);
    if (new TextEncoder().encode(data.get("search").trim()).length > 512) {
      feedback.textContent = "Shorten the title search to 512 bytes or less.";
      return;
    }
    try {
      if (localStorage.getItem(prefix + name) !== null) {
        feedback.textContent = "That name is already saved. Choose another or remove the old view.";
        return;
      }
      localStorage.setItem(prefix + name, query(data));
      render();
      editor.reset();
      feedback.textContent = "Saved “" + name + "” in this browser.";
    } catch {
      feedback.textContent = "Could not save filters in this browser.";
    }
  };
  addEventListener("storage", () => {
    try { render(); } catch { feedback.textContent = "Cannot read saved views."; }
  });
} catch {
  feedback.textContent = "Enable local storage to save your own filters.";
}
