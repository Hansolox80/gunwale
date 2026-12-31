/**
 * The languages of the site. The first one has the addresses without a prefix
 * and is the answer whenever it is not clear which one the visitor wants.
 *
 * To add one: put its files in src/locales and add a line here, in
 * `loadMessages` (src/lib/i18n.tsx), in src/lib/format.ts and in src/regions.ts.
 */
export const LOCALES = [
  { id: "en", short: "EN", name: "English" },
  { id: "pt-BR", short: "PT-BR", name: "Português (Brasil)" },
  { id: "fr", short: "FR", name: "Français" },
  { id: "ru", short: "RU", name: "Русский" },
  { id: "tr", short: "TR", name: "Türkçe" },
  { id: "hi", short: "HI", name: "हिन्दी" },
] as const;

export type Locale = (typeof LOCALES)[number]["id"];

export const DEFAULT_LOCALE: Locale = LOCALES[0].id;

/** What comes before the address of a page: "/pt-br", "/fr", "/ru", "/tr", "/hi", and nothing for English. */
export function prefixOf(locale: Locale): string {
  return locale === DEFAULT_LOCALE ? "" : `/${locale.toLowerCase()}`;
}
