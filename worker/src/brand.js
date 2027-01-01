// Shared brand mark and favicon for guichet's web UI.

const BELL =
  '<path d="M14.5 8h3v2C24 10.7 29 15.5 29.5 22h-27C3 15.5 8 10.7 14.5 10ZM2 24h28l2 4H0Z"/>' +
  '<rect x="11" y="4" width="10" height="3" rx="1.5"/>';

export const BRAND_MARK = `<svg class="brand-mark" aria-hidden="true" viewBox="0 0 32 32" width="24" height="24">${BELL}</svg>`;

/** Also used in the README and docs as docs/public/favicon.svg. */
export const FAVICON_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">
  <style>
    path { fill: #1b1158; }
    rect { fill: #ff4c0a; }
    @media (prefers-color-scheme: dark) {
      path { fill: #c3c0ff; }
      rect { fill: #ff7842; }
    }
  </style>
  ${BELL}
</svg>
`;
