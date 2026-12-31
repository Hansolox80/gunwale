import { useI18n } from "../lib/i18n";

/*
  Two made-up sites for the drawn window, on addresses that nobody can own
  (.example). Sites always get a white canvas, also when the browser is dark.
*/

export function Glossary() {
  const { glossary } = useI18n().t.app;
  return (
    <div className="site glossary">
      <p className="site-bar">
        <span>{glossary.site}</span>
        <span>A B C D E F G H I</span>
      </p>
      <div className="site-main">
        <strong>{glossary.word}</strong>
        <em>{glossary.kind}</em>
        <p>{glossary.definition}</p>
        <figure>
          <Hull keel={glossary.keel} />
          {glossary.figure}
        </figure>
        <p>{glossary.origin}</p>
        <p className="site-next">{glossary.next}</p>
      </div>
    </div>
  );
}

function Hull({ keel }: { keel: string }) {
  return (
    <svg viewBox="0 0 430 176" fill="none" strokeLinecap="round" strokeLinejoin="round">
      <path d="M0 112h130m192 0h108" stroke="#6b93b8" strokeWidth="1.5" strokeDasharray="7 6" />
      <g transform="translate(39)" stroke="#3c4654" strokeWidth="1.6">
        <path
          d="M84 38c5 58 44 98 103 104 59-6 98-46 103-104h-13c-6 50-39 85-90 91-51-6-84-41-90-91Z"
          fill="#e9edf2"
        />
        <path d="M104 74c32-7 134-7 166 0" />
        <path d="M181 142h12v16h-12Z" fill="#c4ccd6" />
        <path d="M78 26h26v13H78Zm192 0h26v13h-26Z" fill="#1f5f99" stroke="#174b7a" />
      </g>
      <path d="M72 32h38M238 151h34" stroke="#3c4654" strokeWidth="1.2" />
      <g fill="#1d2430" fontSize="17">
        <text y="38" fontWeight="700">
          gunwale
        </text>
        <text x="280" y="157">
          {keel}
        </text>
      </g>
    </svg>
  );
}

/** Heights of the table, in metres, and the hours of the day they fall on. */
const TIDES: [hour: number, metres: number][] = [
  [-2.6, 0.35],
  [3.7, 2.1],
  [9.95, 0.4],
  [16.13, 2.3],
  [22.52, 0.3],
  [28.6, 2.1],
];

export function Tides() {
  const { tides } = useI18n().t.app;
  return (
    <div className="site tides">
      <p className="site-bar">
        <span>{tides.site}</span>
        <span>{tides.nav}</span>
      </p>
      <div className="site-main">
        <strong>{tides.place}</strong>
        <p>{tides.today}</p>
        <TideCurve />
        <ul>
          {tides.rows.map(([name, hour, height]) => (
            <li key={hour}>
              <span>{name}</span>
              <span>{hour}</span>
              <span>{height}</span>
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

function TideCurve() {
  const points = TIDES.map(([hour, metres]) => [(hour / 24) * 560, 170 - metres * 62] as const);
  const curve = points
    .slice(1)
    .map(([x, y], index) => {
      const [fromX, fromY] = points[index] ?? [0, 0];
      const middle = (fromX + x) / 2;
      return `C${middle.toFixed(1)} ${fromY.toFixed(1)} ${middle.toFixed(1)} ${y.toFixed(1)} ${x.toFixed(1)} ${y.toFixed(1)}`;
    })
    .join("");
  const [startX, startY] = points[0] ?? [0, 0];
  const line = `M${startX.toFixed(1)} ${startY.toFixed(1)}${curve}`;
  return (
    <svg viewBox="0 0 560 200" fill="none">
      <path d={`${line}V178H${startX.toFixed(1)}Z`} fill="#dce9f4" />
      <path d={line} stroke="#1f5f99" strokeWidth="2.5" />
      <path d="M0 178h560M140 178v6M280 178v6M420 178v6" stroke="#aeb8c5" strokeWidth="1.5" />
      <g fill="#6a7484" fontSize="13" textAnchor="middle">
        <text x="140" y="198">06:00</text>
        <text x="280" y="198">12:00</text>
        <text x="420" y="198">18:00</text>
      </g>
      {points.slice(1, 5).map(([x, y]) => (
        <circle key={x} cx={x} cy={y} r="5" fill="#ffffff" stroke="#1f5f99" strokeWidth="2.5" />
      ))}
    </svg>
  );
}
