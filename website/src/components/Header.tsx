import { useRef } from "react";
import { useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";
import { PATREON, REPOSITORY } from "../lib/releases";
import { DownloadButton } from "./DownloadButton";
import { GitHubIcon, Icon } from "./Icon";
import { LanguageMenu, LanguageSwitch, ThemeButton, ThemeSwitch } from "./Preferences";
import { AppIcon } from "./Ship";

function useLinks() {
  const { t, page, locale } = useI18n();
  const home = addressOf("home", locale);
  return [
    { href: `${home}#features`, text: t.nav.features },
    { href: `${home}#performance`, text: t.nav.performance },
    { href: addressOf("privacy", locale), text: t.nav.privacy, current: page === "privacy" },
    { href: `${home}#downloads`, text: t.nav.downloads },
  ];
}

/** Opens and closes the menu, also without scripts. Browsers that don't know `command` yet do it with the click. */
const command = (name: "show-modal" | "close") => ({
  command: name,
  commandfor: "menu",
  onClick() {
    if ("commandForElement" in HTMLButtonElement.prototype) return;
    const menu = document.getElementById("menu") as HTMLDialogElement;
    if (name === "close") menu.close();
    else menu.showModal();
  },
});

export function Header() {
  const { t, locale } = useI18n();
  const menu = useRef<HTMLDialogElement>(null);
  const links = useLinks();

  return (
    <>
      <a
        href="#content"
        className="sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-20 focus:rounded-md focus:bg-surface focus:px-4 focus:py-2"
      >
        {t.nav.skip}
      </a>
      <header className="sticky top-0 z-10 border-b border-line bg-page">
        <div className="wrap grid h-14 grid-cols-[1fr_auto] items-center gap-4 md:max-lg:gap-2 md:grid-cols-[minmax(max-content,1fr)_auto_minmax(max-content,1fr)]">
          <a
            href={addressOf("home", locale)}
            aria-label={t.nav.home}
            className="flex min-h-11 items-center gap-2.5 justify-self-start font-display text-[1.0625rem] font-semibold tracking-[-0.012em]"
          >
            <AppIcon className="size-9" />
            Gunwale
          </a>
          <nav aria-label={t.nav.label} className="hidden md:block">
            <ul className="flex">
              {links.map(({ href, text, current }) => (
                <li key={href}>
                  <a
                    href={href}
                    aria-current={current ? "page" : undefined}
                    className="flex min-h-9 items-center rounded-md px-2 text-sm text-soft transition-colors hover:text-ink aria-[current]:text-ink lg:px-3.5 pointer-coarse:min-h-11"
                  >
                    {text}
                  </a>
                </li>
              ))}
            </ul>
          </nav>
          <div className="hidden items-center justify-self-end md:flex">
            <a
              href={REPOSITORY}
              className="mr-1 flex min-h-9 items-center gap-2 rounded-md px-2.5 text-sm text-soft transition-colors hover:text-ink pointer-coarse:min-h-11 pointer-coarse:min-w-11 pointer-coarse:justify-center"
            >
              <GitHubIcon className="size-4.5" />
              <span className="max-lg:sr-only">GitHub</span>
            </a>
            <a
              href={PATREON}
              title={t.nav.support}
              className="mr-1 flex min-h-9 items-center gap-2 rounded-md px-2.5 text-sm text-soft transition-colors hover:text-ink pointer-coarse:min-h-11 pointer-coarse:min-w-11 pointer-coarse:justify-center"
            >
              <Icon name="heart" className="size-4.5" />
              <span className="whitespace-nowrap max-xl:sr-only">{t.nav.support}</span>
            </a>
            <LanguageMenu />
            <ThemeButton />
          </div>
          <button
            type="button"
            aria-haspopup="dialog"
            aria-label={t.nav.openMenu}
            {...command("show-modal")}
            className="-mr-2.5 grid size-11 place-items-center rounded-md md:hidden"
          >
            <Icon name="menu" className="size-5" />
          </button>
        </div>
      </header>

      {/* The browser keeps the focus inside an open <dialog>, closes it with Esc and gives the focus back. */}
      <dialog
        ref={menu}
        id="menu"
        aria-label={t.nav.menu}
        className="drawer"
        onClick={(event) => {
          if (event.target === event.currentTarget) event.currentTarget.close();
        }}
      >
        <div className="flex min-h-full flex-col gap-6 px-5 pt-1.5 pb-6">
          <div className="flex items-center justify-between">
            <AppIcon className="size-9" />
            <button
              type="button"
              aria-label={t.nav.closeMenu}
              {...command("close")}
              className="-mr-3 grid size-11 place-items-center rounded-md"
            >
              <Icon name="close" className="size-5" />
            </button>
          </div>
          <nav aria-label={t.nav.label} onClick={() => menu.current?.close()}>
            <ul className="divide-y divide-line border-y border-line">
              {[...links, { href: REPOSITORY, text: "GitHub", current: false }, { href: PATREON, text: t.nav.support, current: false }].map(({ href, text, current }) => (
                <li key={href}>
                  <a
                    href={href}
                    aria-current={current ? "page" : undefined}
                    className="flex min-h-12 items-center text-[1.0625rem] font-medium"
                  >
                    {text}
                  </a>
                </li>
              ))}
            </ul>
          </nav>
          <LanguageSwitch />
          <ThemeSwitch />
          <div className="mt-auto grid" onClick={() => menu.current?.close()}>
            <DownloadButton />
          </div>
        </div>
      </dialog>
    </>
  );
}
