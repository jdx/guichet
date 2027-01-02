import { useState } from "preact/hooks";

const HEIGHT = 40;

/** The points of a line, in pieces, because what isn't known is left out. */
function pieces(values, y) {
  const found = [];
  let piece;
  values.forEach((value, x) => {
    if (value == null) piece = undefined;
    else if (piece) piece.push([x, y(value)]);
    else found.push((piece = [[x, y(value)]]));
  });
  return found;
}

const line = points => "M" + points.map(([x, y]) => `${x} ${y}`).join("L");

const area = points => `${line(points)}L${points.at(-1)[0]} ${HEIGHT}L${points[0][0]} ${HEIGHT}Z`;

const time = seconds => new Date(seconds * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** How many jobs waited and ran in the last day. What waits and runs now is its last point, or
 * `null` if that isn't known. */
export function Trend({ chart, name, waiting, running }) {
  const [at, setAt] = useState(null);
  const waits = [...chart.waiting, waiting];
  const runs = [...chart.running, running];
  const last = waits.length - 1;
  const most = Math.max(1, ...waits, ...runs);
  const y = value => Math.round((HEIGHT - 1 - (value / most) * (HEIGHT - 3)) * 100) / 100;
  const peak = waits.reduce((best, value, i) => (value > (waits[best] ?? -1) ? i : best), last);
  const when = i => (i === last ? "now" : `${time(chart.from + i * chart.step)}–${time(chart.from + (i + 1) * chart.step)}`);
  const read = i => (waits[i] == null ? `${when(i)}: not known` : `${when(i)}: ${waits[i]} waiting, ${runs[i]} running`);
  const highest = waits[peak] == null ? "not known" : `${waits[peak]}, ${when(peak)}`;
  const point = event => {
    const { left, width } = event.currentTarget.getBoundingClientRect();
    setAt(Math.min(last, Math.max(0, Math.round(((event.clientX - left) / width) * last))));
  };
  const key = event => {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!by) return;
    event.preventDefault();
    setAt(Math.min(last, Math.max(0, (at ?? last + 1) + by)));
  };
  return (
    <div class="queue-chart">
      <svg viewBox={`0 0 ${last} ${HEIGHT}`} preserveAspectRatio="none" role="img" tabIndex={0}
        aria-label={`Jobs for ${name} in the last 24 hours. Most waiting: ${highest}.`}
        onPointerMove={point} onPointerDown={point} onKeyDown={key} onBlur={() => setAt(null)}
        onPointerLeave={event => event.pointerType === "mouse" && setAt(null)}>
        {pieces(waits, y).map(points => <path key={"a" + points[0][0]} class="waiting-area" d={area(points)} />)}
        {pieces(runs, y).map(points => <path key={"r" + points[0][0]} class="running" d={line(points)} />)}
        {pieces(waits, y).map(points => <path key={"w" + points[0][0]} class="waiting" d={line(points)} />)}
        {at != null && <line class="cursor" x1={at} x2={at} y1="0" y2={HEIGHT} />}
      </svg>
      <div class="queue-chart-text">
        <span>24 hours ago</span>
        <span aria-live="polite">
          {at != null ? read(at) : <><span class="queue-key" />waiting <span class="queue-key running" />running · up to {most}</>}
        </span>
        <span>now</span>
      </div>
    </div>
  );
}

const DAY_NAMES = ["6d ago", "5d ago", "4d ago", "3d ago", "2d ago", "1d ago", "last 24h"];

/** How long jobs waited on each of the last seven days. */
export function Waited({ days, lasted }) {
  if (!days.some(Boolean)) return null;
  const most = Math.max(1, ...days.map(day => day?.slow ?? 0));
  const bar = (seconds, type) => {
    const height = Math.max(0.5, (seconds / most) * HEIGHT);
    return <rect class={type} x="2" width="6" y={HEIGHT - height} height={height} />;
  };
  const row = (name, value) => (
    <tr><th scope="row">{name}</th>{days.map((day, i) => <td key={i}>{day ? value(day) : "–"}</td>)}</tr>
  );
  return (
    <details>
      <summary>Waits over 7 days</summary>
      <div class="queue-days">
        <table>
          <thead>
            <tr aria-hidden="true">
              <td />
              {days.map((day, i) => (
                <td key={i}>
                  <svg viewBox={`0 0 10 ${HEIGHT}`} preserveAspectRatio="none">
                    {day && bar(day.slow, "slow")}
                    {day && bar(day.median, "median")}
                  </svg>
                </td>
              ))}
            </tr>
            <tr><td />{DAY_NAMES.map(name => <th key={name} scope="col">{name}</th>)}</tr>
          </thead>
          <tbody>
            {row("Median", day => lasted(day.median))}
            {row("Slowest 5%", day => lasted(day.slow))}
            {row("Jobs", day => day.jobs)}
          </tbody>
        </table>
      </div>
    </details>
  );
}
