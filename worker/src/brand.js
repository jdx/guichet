// Shared brand mark and favicon for guichet's web UI.

const BELL =
  '<path d="M14.5 8h3v2C24 10.7 29 15.5 29.5 22h-27C3 15.5 8 10.7 14.5 10ZM2 24h28l2 4H0Z"/>' +
  '<rect x="11" y="4" width="10" height="3" rx="1.5"/>';

export const BRAND_MARK = `<svg class="brand-mark" aria-hidden="true" viewBox="0 0 32 32" width="24" height="24">${BELL}</svg>`;

/**
 * Render the service-bell favicon with optional notification indicators:
 * - `inbox`: red dot at top-left when items need attention in Inbox.
 * - `ready`: green dot at top-right when pull requests are ready to ship.
 */
export function faviconSvg({ inbox = false, ready = false } = {}) {
  const light = ["path { fill: #1b1158; }", "rect { fill: #ff4c0a; }"];
  const dark = ["path { fill: #c3c0ff; }", "rect { fill: #ff7842; }"];
  const dots = [];
  if (inbox) {
    light.push(".inbox { fill: #e02424; }");
    dark.push(".inbox { fill: #ff5555; }");
    dots.push('<circle class="inbox" cx="5" cy="5" r="5"/>');
  }
  if (ready) {
    light.push(".ready { fill: #16a34a; }");
    dark.push(".ready { fill: #22c55e; }");
    dots.push('<circle class="ready" cx="27" cy="5" r="5"/>');
  }
  const extra = dots.length ? `\n  ${dots.join("")}` : "";
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <style>
    ${light.join("\n    ")}
    @media (prefers-color-scheme: dark) {
      ${dark.join("\n      ")}
    }
  </style>
  ${BELL}${extra}
</svg>
`;
}

/** Also used in the README and docs as docs/public/favicon.svg. */
export const FAVICON_SVG = /* @__PURE__ */ faviconSvg();

/** Whether a dashboard snapshot has Inbox items and/or pull requests ready to ship. */
export function faviconState(data) {
  const inbox =
    (data?.incidents?.count ?? 0) +
      (data?.deployments?.count ?? 0) +
      (data?.failures?.count ?? 0) +
      (data?.security?.count ?? 0) +
      (data?.waiting?.count ?? 0) >
    0;
  const ready = (data?.ready?.count ?? 0) > 0;
  return { inbox, ready };
}

/** Same-origin `/favicon.svg` URL for the current indicator state. */
export function faviconHref(data) {
  const { inbox, ready } = faviconState(data);
  if (inbox && ready) return "/favicon.svg?badge=both";
  if (inbox) return "/favicon.svg?badge=inbox";
  if (ready) return "/favicon.svg?badge=ready";
  return "/favicon.svg";
}
