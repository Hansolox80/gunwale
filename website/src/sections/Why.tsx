import { useI18n } from "../lib/i18n";

export function Why() {
  const { why } = useI18n().t;
  const { diagram } = why;
  return (
    <section aria-labelledby="why" className="section">
      <div className="wrap">
        <h2 id="why" className="text-h2">
          {why.title}
        </h2>
        <p className="mt-4 max-w-[42rem] text-lead text-soft">{why.intro}</p>

        <div className="mt-10 grid items-start gap-x-14 gap-y-10 lg:mt-14 lg:grid-cols-[minmax(0,7fr)_minmax(0,5fr)]">
          {/* What each browser installs stands on the waterline; what the system already has is below it. */}
          <div role="img" aria-label={diagram.alt} className="hulls">
            <div className="hulls-above">
              <p className="hulls-side">{diagram.installed}</p>
              <div className="hulls-stack">
                <p className="hulls-name">{diagram.bundled}</p>
                <p className="hulls-block">{diagram.interface}</p>
                <p className="hulls-block hulls-engine">
                  {diagram.engine}
                  <small>{diagram.engineNote}</small>
                </p>
              </div>
              <div className="hulls-stack">
                <p className="hulls-name">Gunwale</p>
                <p className="hulls-block hulls-ours">{diagram.rust}</p>
              </div>
            </div>
            <div className="hulls-below">
              <p className="hulls-side">{diagram.present}</p>
              <p className="hulls-block hulls-unused">
                {diagram.engines}
                <small>{diagram.unused}</small>
              </p>
              <p className="hulls-block hulls-used">
                {diagram.engines}
                <small>{diagram.used}</small>
              </p>
            </div>
          </div>

          <ol className="divide-y divide-line border-y border-line">
            {why.steps.map(({ title, text }) => (
              <li key={title} className="py-5 first:pt-4">
                <h3 className="text-h3">{title}</h3>
                <p className="mt-1.5 text-soft">{text}</p>
              </li>
            ))}
          </ol>
        </div>
      </div>
    </section>
  );
}
