import { renderMermaidSVG } from "beautiful-mermaid";

self.onmessage = ({ data: { source, dark } }) => {
  try {
    const colors = dark ? { bg: "#1a1e22", fg: "#e4e9ec" } : { bg: "#f6f7fa", fg: "#182026" };
    self.postMessage(renderMermaidSVG(source, colors));
  } catch {
    self.postMessage(null);
  }
};
