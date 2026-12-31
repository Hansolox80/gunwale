import type { ReactNode } from "react";
import { rich, useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";
import { PATREON, REPOSITORY, useReleases } from "../lib/releases";
import { Logo } from "./Logo";

export function Footer() {
  const { t, locale } = useI18n();
  const { main } = useReleases();
  const home = addressOf("home", locale);
  return (
    <footer className="border-t border-line bg-band">
      <div className="wrap grid grid-cols-2 gap-x-6 gap-y-10 py-12 md:grid-cols-[minmax(0,2fr)_1fr_1fr] md:gap-x-10 md:py-16">
        <div className="col-span-2 md:col-span-1">
          <Logo className="size-14" />
          <p className="mt-4 max-w-72 text-sm text-soft">{t.footer.text}</p>
          <p className="mt-1 max-w-72 text-sm text-soft">
            {rich(t.footer.license, {
              license: (text) => (
                <a className="link" href={`${REPOSITORY}/blob/main/LICENSE`}>
                  {text}
                </a>
              ),
            })}
          </p>
        </div>
        <Column title={t.footer.site}>
          <a href={`${home}#features`}>{t.nav.features}</a>
          <a href={`${home}#performance`}>{t.nav.performance}</a>
          <a href={`${home}#downloads`}>{t.nav.downloads}</a>
          <a href={`${home}#news`}>{t.footer.news}</a>
          <a href={`${home}#faq`}>{t.footer.faq}</a>
          <a href={addressOf("privacy", locale)}>{t.footer.policy}</a>
        </Column>
        <Column title={t.footer.project}>
          <a href={REPOSITORY}>GitHub</a>
          <a href={`${REPOSITORY}/releases`}>{t.footer.releases}</a>
          <a href={`${REPOSITORY}/issues`}>{t.footer.issues}</a>
          <a href={main.current.url}>{t.footer.notes}</a>
          <a href={PATREON}>{t.nav.support}</a>
          <a href={addressOf("supporters", locale)}>{t.footer.supporters}</a>
        </Column>
      </div>
    </footer>
  );
}

function Column({ title, children }: { title: string; children: ReactNode[] }) {
  return (
    <div>
      <h2 className="text-sm tracking-normal">{title}</h2>
      <ul className="mt-2 text-sm text-soft [&_a]:inline-flex [&_a]:min-h-9 pointer-coarse:[&_a]:min-h-11 [&_a]:items-center [&_a]:transition-colors [&_a:hover]:text-ink">
        {children.map((link, index) => (
          <li key={index}>{link}</li>
        ))}
      </ul>
    </div>
  );
}
