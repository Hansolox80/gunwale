import { createContext, Fragment, type ReactNode, useContext } from "react";
import type home from "../locales/en/home.json";
import type privacy from "../locales/en/privacy.json";
import type site from "../locales/en/site.json";
import type supporters from "../locales/en/supporters.json";
import type { Locale } from "./locales";
import type { PageId } from "./pages";

type Site = typeof site;
type Home = typeof home;
type Privacy = typeof privacy;
type Supporters = typeof supporters;

/**
 * The texts of the site. A page loads only its own (home.json, privacy.json or
 * supporters.json)
 * and what every page shows (site.json), so the others are missing at run time.
 * A component on the wrong page can't go unnoticed: the build draws every page
 * in every language and stops there.
 */
export type Messages = Site & Home & Privacy & Supporters;

type File<Texts> = () => Promise<{ default: Texts }>;

/** Every language has the same keys as English: `tsc` stops the build when one is missing. */
const files: Record<Locale, { site: File<Site>; home: File<Home>; privacy: File<Privacy>; supporters: File<Supporters> }> = {
  en: {
    site: () => import("../locales/en/site.json"),
    home: () => import("../locales/en/home.json"),
    privacy: () => import("../locales/en/privacy.json"),
    supporters: () => import("../locales/en/supporters.json"),
  },
  "pt-BR": {
    site: () => import("../locales/pt-BR/site.json"),
    home: () => import("../locales/pt-BR/home.json"),
    privacy: () => import("../locales/pt-BR/privacy.json"),
    supporters: () => import("../locales/pt-BR/supporters.json"),
  },
  fr: {
    site: () => import("../locales/fr/site.json"),
    home: () => import("../locales/fr/home.json"),
    privacy: () => import("../locales/fr/privacy.json"),
    supporters: () => import("../locales/fr/supporters.json"),
  },
  ru: {
    site: () => import("../locales/ru/site.json"),
    home: () => import("../locales/ru/home.json"),
    privacy: () => import("../locales/ru/privacy.json"),
    supporters: () => import("../locales/ru/supporters.json"),
  },
  tr: {
    site: () => import("../locales/tr/site.json"),
    home: () => import("../locales/tr/home.json"),
    privacy: () => import("../locales/tr/privacy.json"),
    supporters: () => import("../locales/tr/supporters.json"),
  },
  hi: {
    site: () => import("../locales/hi/site.json"),
    home: () => import("../locales/hi/home.json"),
    privacy: () => import("../locales/hi/privacy.json"),
    supporters: () => import("../locales/hi/supporters.json"),
  },
};

export async function loadMessages(page: PageId, locale: Locale): Promise<Messages> {
  const [shared, own] = await Promise.all([
    files[locale].site(),
    page === "notFound" ? undefined : files[locale][page](),
  ]);
  return { ...shared.default, ...own?.default } as Messages;
}

interface I18n {
  page: PageId;
  locale: Locale;
  t: Messages;
}

const Context = createContext<I18n | null>(null);

export function I18nProvider({ children, ...value }: I18n & { children: ReactNode }) {
  return <Context value={value}>{children}</Context>;
}

export function useI18n(): I18n {
  const value = useContext(Context);
  if (!value) throw new Error("useI18n needs an I18nProvider");
  return value;
}

/** `fill("Version {version}", { version: "1.0" })` */
export function fill(text: string, values: Record<string, string>): string {
  return text.replace(/\{(\w+)\}/g, (whole, key: string) => values[key] ?? whole);
}

const nowrap = (words: string) => <span className="whitespace-nowrap">{words}</span>;

/**
 * Text with marks: `rich("Read the <notes>notes</notes>", { notes: (text) => <a…>{text}</a> })`.
 * `<nowrap>` keeps its words on one line. Any other mark without an entry in
 * `marks` becomes `<code>`, `<strong>`… of the same name.
 */
export function rich(text: string, marks: Record<string, (text: string) => ReactNode> = {}): ReactNode[] {
  const parts: ReactNode[] = [];
  let end = 0;
  for (const match of text.matchAll(/<(\w+)>(.*?)<\/\1>/g)) {
    const [whole, name = "", inner = ""] = match;
    if (match.index > end) parts.push(text.slice(end, match.index));
    const Tag = name as "code" | "strong";
    const render = name === "nowrap" ? nowrap : marks[name];
    parts.push(<Fragment key={match.index}>{render ? render(inner) : <Tag>{inner}</Tag>}</Fragment>);
    end = match.index + whole.length;
  }
  if (end < text.length) parts.push(text.slice(end));
  return parts;
}
