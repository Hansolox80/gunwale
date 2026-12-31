import type { ComponentType } from "react";
import { Footer } from "./components/Footer";
import { Header } from "./components/Header";
import { I18nProvider, type Messages } from "./lib/i18n";
import type { Locale } from "./lib/locales";
import type { PageId } from "./lib/pages";
import { ReleasesProvider } from "./lib/releases";

/** The content of each page is a file of its own, so a page doesn't load the others. */
export const VIEWS: Record<PageId, () => Promise<ComponentType>> = {
  home: async () => (await import("./pages/Home")).Home,
  privacy: async () => (await import("./pages/Privacy")).Privacy,
  supporters: async () => (await import("./pages/Supporters")).Supporters,
  notFound: async () => (await import("./pages/NotFound")).NotFound,
};

interface Props {
  page: PageId;
  view: ComponentType;
  locale: Locale;
  messages: Messages;
}

export function App({ page, view: View, locale, messages }: Props) {
  return (
    <I18nProvider page={page} locale={locale} t={messages}>
      <ReleasesProvider>
        <Header />
        <main id="content">
          <View />
        </main>
        <Footer />
      </ReleasesProvider>
    </I18nProvider>
  );
}
