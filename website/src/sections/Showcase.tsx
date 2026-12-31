import { useState } from "react";
import pictures from "virtual:screenshots";
import { Keys } from "../components/Keys";
import { Tabs } from "../components/Tabs";
import { rich, useI18n } from "../lib/i18n";
import type { Locale } from "../lib/locales";
import type { Theme } from "../lib/system";
import type { ThemeId } from "../mock/themes";
import { BrowserWindow, type View } from "../mock/Window";

/** File names in public/screenshots: see website/README.md. */
const VIEWS: { id: View; file: string }[] = [
  { id: "newTab", file: "new-tab" },
  { id: "settings", file: "settings" },
  { id: "split", file: "split-view" },
  { id: "shield", file: "shield" },
];

/** The picture of a view: in the language of the page first, then in any, and in the other theme if it is the only one. */
function pictureOf(file: string, theme: Theme, locale: Locale): string | undefined {
  const other = theme === "dark" ? "light" : "dark";
  for (const name of [`${file}-${theme}.${locale}`, `${file}-${theme}`, `${file}-${other}.${locale}`, `${file}-${other}`]) {
    const found = pictures.find((picture) => picture.slice(0, picture.lastIndexOf(".")) === name);
    if (found) return `/screenshots/${found}`;
  }
  return undefined;
}

export function Showcase() {
  const { t, locale } = useI18n();
  const [view, setView] = useState<View>("newTab");
  const [windowTheme, setWindowTheme] = useState<ThemeId>();
  const text = t.showcase[view];
  const file = VIEWS.find(({ id }) => id === view)?.file ?? "";
  const dark = pictureOf(file, "dark", locale);
  const light = pictureOf(file, "light", locale);

  return (
    <>
      <div className="wrap scene-tabs">
        <Tabs
          label={t.showcase.label}
          name="showcase"
          tabs={VIEWS.map(({ id }) => ({ id, text: t.showcase[id].name }))}
          panelOf={() => "showcase-panel"}
          value={view}
          onChange={setView}
        />
      </div>
      <div className="scene-sea" />
      <div
        role="tabpanel"
        id="showcase-panel"
        aria-labelledby={`showcase-tab-${view}`}
        tabIndex={0}
        className="wrap scene-window"
      >
        <div role="img" aria-label={text.alt} className="stage">
          {dark && light ? (
            <>
              <Picture src={dark} theme="dark" />
              <Picture src={light} theme="light" />
            </>
          ) : (
            <BrowserWindow view={view} onView={setView} theme={windowTheme} onTheme={setWindowTheme} />
          )}
        </div>
      </div>
      <p className="wrap scene-caption text-sm text-soft">
        {rich(text.caption, { keys: (keys) => <Keys>{keys}</Keys> })}
      </p>
    </>
  );
}

function Picture({ src, theme }: { src: string; theme: Theme }) {
  return (
    <img
      src={src}
      alt=""
      width={1280}
      height={820}
      // The picture of the other theme is hidden, and a hidden lazy picture is never downloaded.
      loading="lazy"
      decoding="async"
      data-for-theme={theme}
      className="h-auto w-full rounded-lg shadow-(--window-shadow) ring-1 ring-line-strong"
    />
  );
}
