import { change, megabytes, wholeNumber } from "../lib/format";
import { fill, rich, useI18n } from "../lib/i18n";
import { REPOSITORY } from "../lib/releases";

/** Every table that the numbers of this section come from. */
const TABLES = `${REPOSITORY}#benchmarks-windows`;

/**
 * Private bytes of the browser and its pages on Windows, 1.0-b8, in MB: with all
 * tabs awake, and 25 s after "Sleep now". From the first table of the README.
 */
const MEASURED = [
  { tabs: 10, awake: 567, asleep: 225 },
  { tabs: 50, awake: 2145, asleep: 299 },
] as const;

const DEEPEST = 2400;
const MARKS = [0, 400, 800, 1200, 1600, 2000, 2400];

export function Performance() {
  const { t } = useI18n();
  const { performance: text } = t;
  const { idle, method } = text;
  return (
    <section id="performance" aria-labelledby="performance-title">
      <div className="border-t border-line pt-[clamp(4rem,2.5rem+5.5vw,7.5rem)]">
        <div className="wrap">
          <h2 id="performance-title" className="text-h2">
            {text.title}
          </h2>
          <p className="mt-4 max-w-[42rem] text-lead text-soft">{rich(text.text)}</p>

          <h3 className="mt-10 text-h3 lg:mt-14">{idle.title}</h3>
          <div className="mt-4 grid gap-x-14 gap-y-8 md:grid-cols-2">
            <Idle system="Windows" rows={idle.windows} />
            <Idle system="Linux" rows={idle.linux} />
          </div>
        </div>
      </div>

      <MemoryChart />

      <div className="bg-band pt-4 pb-[clamp(4rem,2.5rem+5.5vw,7.5rem)]">
        <div className="wrap grid gap-x-14 gap-y-3 text-sm text-soft md:grid-cols-2">
          <h3 className="font-sans text-sm tracking-normal text-ink md:col-span-2">{method.title}</h3>
          <p>{rich(method.text)}</p>
          <p>
            {method.limits}{" "}
            <a className="link" href={`${REPOSITORY}/tree/main/benchmarks`}>
              {method.link}
            </a>
            .{" "}
            <a className="link" href={TABLES}>
              {method.raw}
            </a>
            .
          </p>
        </div>
      </div>
    </section>
  );
}

function Idle({ system, rows }: { system: string; rows: string[][] }) {
  return (
    <div>
      <h4 className="font-semibold">{system}</h4>
      <dl className="mt-2 divide-y divide-line border-y border-line">
        {rows.map(([value, note]) => (
          <div key={value} className="grid grid-cols-[7.25rem_minmax(0,1fr)] items-baseline gap-4 py-3">
            <dt className="font-mono text-[1.1875rem] tracking-[-0.03em]">{value}</dt>
            <dd className="text-sm text-soft">{note}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

/** The bars hang from the waterline, like the draught of a ship: more weight, deeper. */
function MemoryChart() {
  const { t, locale } = useI18n();
  const { chart } = t.performance;
  const depth = (memory: number) => `${(memory / DEEPEST) * 100}%`;
  const tabs = (count: number) => fill(chart.tabs, { count: String(count) });

  return (
    <figure aria-labelledby="chart-title" className="mt-14 lg:mt-20">
      <figcaption className="wrap">
        <h3 id="chart-title" className="text-h3">
          {chart.title}
        </h3>
        <div className="mt-1.5 flex flex-wrap items-baseline justify-between gap-x-10 gap-y-3 text-sm text-soft">
          <p className="max-w-[42rem]">{chart.subtitle}</p>
          <ul className="flex gap-5">
            <li className="key">{chart.awake}</li>
            <li className="key key-accent">{chart.asleep}</li>
          </ul>
        </div>
      </figcaption>

      <div className="draught" aria-hidden="true">
        <div className="wrap draught-names">
          {MEASURED.map(({ tabs: count }) => (
            <p key={count}>{tabs(count)}</p>
          ))}
        </div>
        <div className="draught-sea">
          <div className="wrap draught-plot">
            <ul className="draught-marks">
              {MARKS.map((mark) => (
                <li key={mark} style={{ top: depth(mark) }}>
                  {mark % 800 === 0 && <span>{wholeNumber(mark, locale)}</span>}
                </li>
              ))}
            </ul>
            {MEASURED.map(({ tabs: count, awake, asleep }) => (
              <div key={count} className="draught-group">
                <Bar height={depth(awake)} value={wholeNumber(awake, locale)} name={chart.awake} />
                <Bar accent height={depth(asleep)} value={wholeNumber(asleep, locale)} name={chart.asleep} />
                <p className="draught-change">
                  <strong>{change(awake, asleep, locale)}</strong>
                  {chart.less}
                </p>
              </div>
            ))}
          </div>
        </div>
      </div>

      <div className="bg-band">
        <details className="wrap group">
          <summary className="link inline-flex min-h-11 items-center text-sm">{chart.table}</summary>
          <div role="region" aria-label={chart.title} tabIndex={0} className="overflow-x-auto pb-8">
            <table className="w-full max-w-[42rem] text-left text-xs tabular-nums sm:text-sm [&_td]:py-2.5 [&_td:not(:last-child)]:pr-2 sm:[&_td:not(:last-child)]:pr-6 [&_th]:py-2.5 [&_th:not(:last-child)]:pr-2 sm:[&_th:not(:last-child)]:pr-6 [&_th]:font-medium">
              <thead className="border-b border-line-strong text-soft">
                <tr>
                  <th scope="col">{chart.columnTabs}</th>
                  <th scope="col">{chart.columnAwake}</th>
                  <th scope="col">{chart.columnAsleep}</th>
                  <th scope="col">{chart.columnChange}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-line">
                {MEASURED.map(({ tabs: count, awake, asleep }) => (
                  <tr key={count}>
                    <th scope="row">{count}</th>
                    <td>{megabytes(awake, locale)}</td>
                    <td>{megabytes(asleep, locale)}</td>
                    <td>{change(awake, asleep, locale)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </details>
      </div>
    </figure>
  );
}

interface BarProps {
  height: string;
  value: string;
  name: string;
  accent?: boolean;
}

function Bar({ height, value, name, accent = false }: BarProps) {
  return (
    <div className="draught-bar" data-accent={accent || undefined} style={{ height }}>
      <span className="draught-value">{value}</span>
      <span className="draught-tip">
        <strong>{value} MB</strong>
        {name}
      </span>
    </div>
  );
}
