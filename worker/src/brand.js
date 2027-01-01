// Shared brand mark and favicon for guichet's web UI.

const ARCH_PATH =
  "M8 2h16a6 6 0 0 1 6 6v14H2V8a6 6 0 0 1 6-6Zm0 14a8 8 0 0 1 16 0v6H8v-6Z";
const COUNTER_PATH = "M2 24h28a6 6 0 0 1-6 6H8a6 6 0 0 1-6-6Z";

/** Inline mark styled via `color: var(--act)` so it stays CSP-safe and follows theme colors. */
export const BRAND_MARK =
  `<svg class="brand-mark" aria-hidden="true" viewBox="0 0 32 32" width="22" height="22" fill="none">` +
  `<path fill-rule="evenodd" d="${ARCH_PATH}" fill="currentColor"/>` +
  `<path d="${COUNTER_PATH}" fill="currentColor" opacity=".45"/>` +
  `</svg>`;

/** Standalone SVG favicon adapting to the browser's light/dark color scheme. */
export const FAVICON_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" fill="none">
  <style>
    path { fill: #4543b5; }
    @media (prefers-color-scheme: dark) {
      path { fill: #b7b5ff; }
    }
  </style>
  <path fill-rule="evenodd" d="${ARCH_PATH}"/>
  <path d="${COUNTER_PATH}" opacity=".45"/>
</svg>
`;
