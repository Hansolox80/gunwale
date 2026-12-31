import { useI18n } from "../lib/i18n";
import { type Locale, LOCALES } from "../lib/locales";
import { addressOf } from "../lib/pages";
import { setTheme, useTheme } from "../lib/system";
import { Icon } from "./Icon";

const OPTION =
  "min-h-9 pointer-coarse:min-h-11 pointer-coarse:min-w-11 rounded-md px-2 text-xs font-medium whitespace-nowrap text-soft transition-colors hover:text-ink aria-pressed:bg-hover aria-pressed:text-ink aria-[current]:bg-hover aria-[current]:text-ink";

/** The same page in each language. They are plain links, so they work before the scripts arrive and without them. */
function useLanguages() {
  const { page, locale } = useI18n();
  return LOCALES.map(({ id, name }) => ({
    name,
    link: {
      href: addressOf(page === "notFound" ? "home" : page, id),
      lang: id,
      hrefLang: id,
      "aria-current": id === locale || undefined,
      onClick: (event: { currentTarget: HTMLAnchorElement }) => choose(id, event.currentTarget),
    },
  }));
}

/** Remembers the language for the addresses without one, and opens the other page at the same section. */
function choose(locale: Locale, link: HTMLAnchorElement) {
  try {
    localStorage.setItem("language", locale);
  } catch {
    // Without storage the address keeps the language.
  }
  const above = [...document.querySelectorAll("main section[id]")].filter(
    (section) => section.getBoundingClientRect().top < innerHeight / 3,
  );
  link.hash = above.at(-1)?.id ?? "";
}

/** A list that the browser opens, closes with Esc or a click outside, and keeps above the page (popover). */
export function LanguageMenu() {
  const { t, locale } = useI18n();
  const languages = useLanguages();
  const short = LOCALES.find(({ id }) => id === locale)?.short;
  return (
    <>
      <button
        type="button"
        popoverTarget="languages"
        aria-label={`${t.nav.language}: ${short}`}
        className="flex min-h-9 items-center gap-1 rounded-md px-2 text-xs font-medium whitespace-nowrap text-soft transition-colors hover:bg-hover hover:text-ink pointer-coarse:min-h-11 pointer-coarse:min-w-11 pointer-coarse:justify-center"
      >
        {short}
        <Icon name="down" className="size-3.5" />
      </button>
      <ul id="languages" popover="auto" aria-label={t.nav.language} className="languages">
        {languages.map(({ name, link }) => (
          <li key={link.lang}>
            <a
              {...link}
              className="flex min-h-9 items-center rounded-md px-3 text-sm text-soft transition-colors hover:bg-hover hover:text-ink aria-[current]:text-ink pointer-coarse:min-h-11"
            >
              {name}
              {link["aria-current"] && <Icon name="check" className="ml-auto size-4 text-link" />}
            </a>
          </li>
        ))}
      </ul>
    </>
  );
}

export function LanguageSwitch() {
  const { t } = useI18n();
  const languages = useLanguages();
  return (
    <ul aria-label={t.nav.language} className="grid grid-cols-2 gap-1">
      {languages.map(({ name, link }) => (
        <li key={link.lang}>
          <a {...link} className={`${OPTION} flex min-h-11 items-center justify-center border border-line text-sm`}>
            {name}
          </a>
        </li>
      ))}
    </ul>
  );
}

export function ThemeButton() {
  const { t } = useI18n();
  const theme = useTheme();
  const label = theme === "dark" ? t.nav.toLight : t.nav.toDark;
  return (
    <button
      type="button"
      data-when="live"
      aria-label={label}
      title={label}
      onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
      className="grid size-9 pointer-coarse:size-11 place-items-center rounded-md text-soft transition-colors hover:bg-hover hover:text-ink"
    >
      <Icon name="sun" className="size-4.5" data-for-theme="dark" />
      <Icon name="moon" className="size-4.5" data-for-theme="light" />
    </button>
  );
}

export function ThemeSwitch() {
  const { t } = useI18n();
  const theme = useTheme();
  return (
    <div role="group" aria-label={t.nav.theme} data-when="live" className="grid grid-cols-2 gap-1">
      {(["light", "dark"] as const).map((id) => (
        <button
          key={id}
          type="button"
          aria-pressed={id === theme}
          onClick={() => setTheme(id)}
          className={`${OPTION} flex min-h-11 items-center justify-center gap-2 border border-line text-sm`}
        >
          <Icon name={id === "light" ? "sun" : "moon"} />
          {t.nav[id]}
        </button>
      ))}
    </div>
  );
}
