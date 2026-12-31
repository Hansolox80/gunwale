import { DEFAULT_LOCALE, type Locale, LOCALES, prefixOf } from "./locales.ts";

/** The pages of the site. Each one is a file in dist/, so there is no router: links load them. */
export type PageId = "home" | "privacy" | "supporters" | "notFound";

/** "/privacy" in English, "/pt-br/privacy" in Portuguese. */
export function addressOf(page: Exclude<PageId, "notFound">, locale: Locale): string {
  return `${prefixOf(locale)}/${page === "home" ? "" : page}`;
}

/** The page and the language of an address, for the dev server. In the built site they are in the page itself. */
export function routeAt(path: string): { page: PageId; locale: Locale } {
  const clean = path.replace(/(\/index)?(\.html)?\/*$/, "").toLowerCase();
  for (const { id } of LOCALES) {
    if (clean === prefixOf(id)) return { page: "home", locale: id };
    if (clean === addressOf("privacy", id)) return { page: "privacy", locale: id };
    if (clean === addressOf("supporters", id)) return { page: "supporters", locale: id };
  }
  return { page: "notFound", locale: DEFAULT_LOCALE };
}
