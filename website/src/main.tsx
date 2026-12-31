import { StrictMode } from "react";
import { createRoot, hydrateRoot } from "react-dom/client";
import { App, VIEWS } from "./App";
import { loadMessages } from "./lib/i18n";
import type { Locale } from "./lib/locales";
import type { PageId } from "./lib/pages";
import "./styles.css";

async function start(root: HTMLElement) {
  const html = document.documentElement;
  // The browser is on its way to the page in the visitor's language. This one starts only if that takes too long.
  if ("moving" in html.dataset) await new Promise((done) => setTimeout(done, 1500));

  // Each page is built in its language. The one for wrong addresses is built in English only.
  const page = html.dataset.page as PageId;
  const locale = (page === "notFound" ? html.dataset.language : html.lang) as Locale;
  const [view, messages] = await Promise.all([VIEWS[page](), loadMessages(page, locale)]);
  const app = (
    <StrictMode>
      <App page={page} view={view} locale={locale} messages={messages} />
    </StrictMode>
  );
  if (root.childElementCount > 0 && locale === html.lang) {
    hydrateRoot(root, app);
  } else {
    html.lang = locale;
    document.title = (page === "notFound" ? messages.notFound.meta : messages.meta).title;
    createRoot(root).render(app);
  }
}

const root = document.getElementById("root");
if (root) {
  start(root).catch((error: unknown) => {
    // A file didn't arrive. The built page is complete by itself: only what needs React goes away.
    delete document.documentElement.dataset.live;
    console.error(error);
  });
}
