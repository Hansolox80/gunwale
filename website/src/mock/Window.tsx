import type { CSSProperties, ReactNode } from "react";
import { Icon } from "../components/Icon";
import { SmallShip } from "../components/Ship";
import { fill, type Messages, useI18n } from "../lib/i18n";
import { NewTab } from "./NewTab";
import { Settings } from "./Settings";
import { Glossary, Tides } from "./sites";
import type { ThemeId } from "./themes";

export type View = "newTab" | "settings" | "split" | "shield";

interface Props {
  view: View;
  onView: (view: View) => void;
  /** A theme picked in the drawn Settings. Without one the window follows the site. */
  theme: ThemeId | undefined;
  onTheme: (theme: ThemeId) => void;
}

/**
 * The browser drawn in HTML, a copy of the real interface. It is a picture for
 * assistive technology (the showcase describes it), so what it does with the
 * mouse is only an extra: its tabs change the view, its themes change its colours.
 */
export function BrowserWindow({ view, onView, theme, onTheme }: Props) {
  const { t } = useI18n();
  return (
    <div className="app app-window" data-app-theme={theme} aria-hidden="true">
      <TabStrip view={view} onView={onView} app={t.app} />
      <AddressBar view={view} app={t.app} />
      <div className="app-body">
        {view === "newTab" && <NewTab />}
        {view === "settings" && <Settings theme={theme} onTheme={onTheme} />}
        {view === "split" && (
          <div className="app-split">
            <Glossary />
            <Tides />
          </div>
        )}
        {view === "shield" && (
          <>
            <Glossary />
            <ShieldPanel />
          </>
        )}
      </div>
    </div>
  );
}

type AppText = Messages["app"];

/** Minimise, maximise and close, drawn on 12 x 12. */
const WINDOW_BUTTONS = [
  "M1.5 6.5h9",
  "M2.5 1.5h7a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1Z",
  "m1.5 1.5 9 9m0-9-9 9",
];

function TabStrip({ view, onView, app }: { view: View; onView: (view: View) => void; app: AppText }) {
  const reading = view === "split" || view === "shield";
  const tabs: { name: string; icon: ReactNode; on: boolean; split?: boolean; opens: View }[] = [
    { name: app.newTab, icon: <SmallShip />, on: view === "newTab", opens: "newTab" },
    { name: app.settings, icon: <SmallShip />, on: view === "settings", opens: "settings" },
    { name: app.glossary.tab, icon: <Letter hue={16}>G</Letter>, on: reading, split: view === "split", opens: "shield" },
    { name: app.tides.tab, icon: <Letter hue={196}>T</Letter>, on: false, split: view === "split", opens: "split" },
  ];
  const asleep = tabs.filter((tab) => !tab.on && !tab.split).length;

  return (
    <div className="app-strip">
      {tabs.map((tab) => (
        <div
          key={tab.name}
          className="app-tab"
          data-on={tab.on || undefined}
          data-split={tab.split || undefined}
          data-asleep={(!tab.on && !tab.split) || undefined}
          onClick={() => onView(tab.opens)}
        >
          <span className="app-site">{tab.icon}</span>
          <span className="app-tab-name">{tab.name}</span>
          <span className="app-close">
            <Icon name="close" className="app-icon" />
          </span>
        </div>
      ))}
      <span className="app-strip-button">
        <Icon name="plus" className="app-icon" />
      </span>
      <span className="app-pills">
        {view === "split" && (
          <span className="app-pill">
            <Icon name="swap" className="app-icon" />
            <Icon name="close" className="app-icon" />
          </span>
        )}
        <span className="app-pill">
          <Icon name="moon" className="app-icon" />
          {asleep}
        </span>
      </span>
      <span className="app-window-buttons">
        {WINDOW_BUTTONS.map((path) => (
          <span key={path}>
            <svg viewBox="0 0 12 12">
              <path d={path} />
            </svg>
          </span>
        ))}
      </span>
    </div>
  );
}

function Letter({ hue, children }: { hue: number; children: string }) {
  return (
    <span className="app-letter" style={{ "--hue": hue } as CSSProperties}>
      {children}
    </span>
  );
}

function AddressBar({ view, app }: { view: View; app: AppText }) {
  const site = view === "split" || view === "shield";
  return (
    <div className="app-tools">
      <span className="app-tool" data-off={!site || undefined}>
        <Icon name="back" className="app-icon" />
      </span>
      <span className="app-tool" data-off>
        <Icon name="forward" className="app-icon" />
      </span>
      <span className="app-tool" data-off={view === "newTab" || undefined}>
        <Icon name="reload" className="app-icon" />
      </span>
      <span className="app-address">
        <Icon name={view === "newTab" ? "search" : "lock"} className="app-icon" />
        {view === "newTab" ? (
          <span className="app-url" data-empty>
            {app.address}
          </span>
        ) : (
          <span className="app-url">{site ? `${app.glossary.host}/${app.glossary.word}` : "gunwale://settings"}</span>
        )}
        {site && (
          <span className="app-in-address" data-on={view === "shield" || undefined}>
            <Icon name="shield" className="app-icon" />
            {app.shield.count}
          </span>
        )}
        <span className="app-in-address" data-off={!site || undefined}>
          <Icon name="star" className="app-icon" />
        </span>
      </span>
      {(["tabSearch", "download", "private", "stats", "menu"] as const).map((name) => (
        <span key={name} className="app-tool">
          <Icon name={name} className="app-icon" />
        </span>
      ))}
    </div>
  );
}

function ShieldPanel() {
  const { shield, glossary } = useI18n().t.app;
  return (
    <div className="app-panel">
      <div className="app-panel-body">
        <p className="app-panel-title">
          <Icon name="shield" className="app-icon" />
          {shield.title}
        </p>
        <p>{fill(shield.on, { host: glossary.host })}</p>
        <p className="app-panel-count">{shield.blocked}</p>
        <dl>
          {shield.rows.map(([name, count]) => (
            <div key={name}>
              <dt>{name}</dt>
              <dd>{count}</dd>
            </div>
          ))}
        </dl>
        <p className="app-panel-actions">
          <span className="app-button">{shield.pause}</span>
          <span className="app-button">{shield.reload}</span>
        </p>
        <p>{shield.also}</p>
      </div>
      <p className="app-panel-foot">
        {shield.settings}
        <Icon name="forward" className="app-icon" />
      </p>
    </div>
  );
}
