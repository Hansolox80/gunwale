import { rich, useI18n } from "../lib/i18n";
import { REPOSITORY } from "../lib/releases";

/**
 * Written by hand: `news.entries` in each home.json, the newest first. A new
 * version is one more entry there, in the four languages.
 */
export function News() {
  const { news } = useI18n().t;
  return (
    <section id="news" aria-labelledby="news-title" className="section border-t border-line">
      <div className="wrap">
        <h2 id="news-title" className="text-h2">
          {news.title}
        </h2>
        <ol className="mt-8 divide-y divide-line border-y border-line">
          {news.entries.map(({ version, when, items }) => (
            <li key={version} className="grid gap-x-10 gap-y-3 py-6 md:grid-cols-[minmax(0,1fr)_minmax(0,2fr)]">
              <div>
                <h3 className="font-mono text-h3 font-medium">{version}</h3>
                <p className="mt-1 text-sm text-soft">{when}</p>
              </div>
              <ul className="list-disc space-y-1 pl-5 text-soft marker:text-faint">
                {items.map((item) => (
                  <li key={item}>{item}</li>
                ))}
              </ul>
            </li>
          ))}
        </ol>
        <p className="mt-4 text-sm text-soft">
          {rich(news.more, {
            releases: (words) => (
              <a className="link inline-flex min-h-9 items-center pointer-coarse:min-h-11" href={`${REPOSITORY}/releases`}>
                {words}
              </a>
            ),
          })}
        </p>
      </div>
    </section>
  );
}
