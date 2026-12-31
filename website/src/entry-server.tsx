import { renderToString } from "react-dom/server";
import { App, VIEWS } from "./App";
import { loadMessages } from "./lib/i18n";
import { LOCALES, type Locale } from "./lib/locales";
import { addressOf, type PageId } from "./lib/pages";
import { NEWEST } from "./lib/releases";

export { addressOf, LOCALES, NEWEST };

/** One page of the site as HTML, for scripts/prerender.mjs. */
export async function render(page: PageId, locale: Locale) {
  const [view, messages] = await Promise.all([VIEWS[page](), loadMessages(page, locale)]);
  return {
    ...(page === "notFound" ? messages.notFound.meta : messages.meta),
    imageAlt: messages.imageAlt,
    html: renderToString(<App page={page} view={view} locale={locale} messages={messages} />),
  };
}
