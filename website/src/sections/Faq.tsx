import type { ReactNode } from "react";
import { Icon } from "../components/Icon";
import { rich, useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";
import { PATREON, STORE } from "../lib/releases";

const link = (href: string) => (words: string): ReactNode => (
  <a className="link" href={href}>
    {words}
  </a>
);

export function Faq() {
  const { t, locale } = useI18n();
  const { faq } = t;
  const marks = { privacy: link(addressOf("privacy", locale)), check: link("#check"), patreon: link(PATREON), store: link(STORE) };
  return (
    <section id="faq" aria-labelledby="faq-title" className="section border-t border-line">
      <div className="wrap">
        <h2 id="faq-title" className="text-h2">
          {faq.title}
        </h2>
        <div className="mt-8 max-w-[52rem] divide-y divide-line border-y border-line">
          {faq.items.map(({ q, a }) => (
            <details key={q} className="group">
              <summary className="flex min-h-14 items-center justify-between gap-4 rounded-md py-2 font-medium">
                {q}
                <Icon name="down" className="size-4 flex-none text-soft transition-transform group-open:rotate-180" />
              </summary>
              <p className="max-w-[46rem] pb-5 text-soft">{rich(a, marks)}</p>
            </details>
          ))}
        </div>
      </div>
    </section>
  );
}
