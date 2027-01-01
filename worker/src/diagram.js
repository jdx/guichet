import { renderMermaidSVG } from "beautiful-mermaid";

// ELK tests typeof document to decide whether to take over self.onmessage.
// Use its in-process layout in this dedicated worker instead.
globalThis.document = null;

self.onmessage = ({ data: { source, dark } }) => {
  try {
    const colors = dark ? { bg: "#1a1e22", fg: "#e4e9ec", muted: "#c6d2dc" } : { bg: "#f6f7fa", fg: "#182026", muted: "#414c5a" };
    self.postMessage(renderMermaidSVG(source, colors));
  } catch {
    self.postMessage(null);
  }
};
