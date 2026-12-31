import { type CSSProperties, type ReactNode, useState } from "react";
import { Icon } from "../components/Icon";
import { Keys } from "../components/Keys";
import { fill, rich, useI18n } from "../lib/i18n";
import { ThemePreview } from "../mock/ThemePreview";
import { type ThemeId, THEMES } from "../mock/themes";

/** Eight cards, each with a real piece of the browser's interface in its real size. */
export function Features() {
  const { features: text } = useI18n().t;
  return (
    <section id="features" aria-labelledby="features-title" className="section border-t border-line">
      <div className="wrap">
        <h2 id="features-title" className="text-h2">
          {text.title}
        </h2>
        <p className="mt-4 max-w-[42rem] text-lead text-soft">{text.intro}</p>
        <div className="mt-10 grid gap-4 md:grid-cols-2 lg:mt-14 lg:grid-cols-12 lg:gap-5">
          <Blocker />
          <Privacy />
          <Work />
          <Vault />
          <Saver />
          <Themes />
          <Spaces />
          <Machine />
        </div>
      </div>
    </section>
  );
}

interface CardProps {
  title: string;
  text: string;
  className: string;
  children: ReactNode;
}

function Card({ title, text, className, children }: CardProps) {
  return (
    <article className={`flex min-w-0 flex-col overflow-hidden rounded-lg border border-line bg-surface p-5 sm:p-6 ${className}`}>
      <h3 className="text-h3">{title}</h3>
      <p className="mt-2 mb-6 max-w-[34rem] text-sm text-soft">{text}</p>
      <div className="@container mt-auto">{children}</div>
    </article>
  );
}

const WIDE = "lg:col-span-7";
const NARROW = "lg:col-span-5";

function Blocker() {
  const { blocker } = useI18n().t.features;
  return (
    <Card title={blocker.title} text={blocker.text} className={WIDE}>
      <ul aria-label={blocker.group} className="app app-piece app-card">
        {blocker.tiers.map(({ name, text }, index) => (
          <li key={name} className="app-choice" data-on={index === 1 || undefined}>
            <span>
              {name}
              <small>{text}</small>
            </span>
          </li>
        ))}
        {blocker.own.map(([name, value]) => (
          <li key={name} className="app-rules">
            {name}
            <code>{value}</code>
          </li>
        ))}
      </ul>
    </Card>
  );
}

/** What each level turns on (src/privacy.rs). SmartScreen belongs to none: it is always a separate choice. */
const LEVELS = {
  standard: { https: false, gpc: true, dnt: false, smartscreen: false },
  strict: { https: true, gpc: true, dnt: true, smartscreen: false },
};

function Privacy() {
  const { privacy } = useI18n().t.features;
  const [level, setLevel] = useState<keyof typeof LEVELS>("standard");
  const items = LEVELS[level];
  return (
    <Card title={privacy.title} text={privacy.text} className={NARROW}>
      <div className="app app-piece app-card">
        <div role="radiogroup" aria-labelledby="privacy-level" className="app-row">
          <span id="privacy-level">{privacy.group}</span>
          <span className="app-segments">
            {(["standard", "strict"] as const).map((id) => (
              <label key={id}>
                <input type="radio" name="level" checked={id === level} onChange={() => setLevel(id)} />
                {privacy[id]}
              </label>
            ))}
          </span>
        </div>
        <ul className="app-switches">
          {(["https", "gpc", "dnt", "smartscreen"] as const).map((id) => (
            <li key={id}>
              {privacy.items[id]}
              <span className="app-switch" data-on={items[id] || undefined}>
                <span className="sr-only">{items[id] ? privacy.on : privacy.off}</span>
              </span>
            </li>
          ))}
        </ul>
      </div>
      <p className="mt-3 text-xs text-soft">{privacy.note}</p>
    </Card>
  );
}

function Work() {
  const { work } = useI18n().t.features;
  const { typed, completed } = work.address;
  return (
    <Card title={work.title} text={work.text} className={NARROW}>
      <p aria-hidden="true" className="app app-piece app-address app-typing">
        <Icon name="search" className="app-icon" />
        <span className="app-url">
          {typed}
          <mark>{completed}</mark>
        </span>
      </p>
      <dl className="mt-3 -mb-2.5 divide-y divide-line text-sm">
        {work.keys.map(({ name, keys }) => (
          <div key={keys} className="flex min-h-12 items-center justify-between gap-4">
            <dt>{name}</dt>
            <dd>
              <Keys>{keys}</Keys>
            </dd>
          </div>
        ))}
      </dl>
    </Card>
  );
}

function Vault() {
  const { vault } = useI18n().t.features;
  const { shop, popup } = vault;
  return (
    <Card title={vault.title} text={vault.text} className={WIDE}>
      {/* The corner of a window, cut by the edge of the card. */}
      <div aria-hidden="true" className="app app-piece app-corner">
        <div className="app-tools">
          <span className="app-address">
            <Icon name="lock" className="app-icon" />
            <span className="app-url">{shop.address}</span>
            <span className="app-in-address" data-on="">
              <Icon name="key" className="app-icon" />
            </span>
            <span className="app-in-address">
              <Icon name="star" className="app-icon" />
            </span>
          </span>
        </div>
        <div className="site shop">
          <strong>{shop.name}</strong>
          <p>{shop.orders}</p>
          <ul>
            {shop.rows.map(([item, state]) => (
              <li key={item}>
                {item}
                <small>{state}</small>
              </li>
            ))}
          </ul>
        </div>
        <div className="app-save">
          <p className="app-save-title">
            <Icon name="key" className="app-icon" />
            {fill(popup.title, { host: shop.host })}
            <Icon name="close" className="app-icon" />
          </p>
          <p className="app-label">
            {popup.user}
            <span className="app-field">{popup.userValue}</span>
          </p>
          <p className="app-label">
            {popup.password}
            <span className="app-field">
              ••••••••••••
              <Icon name="eye" className="app-icon" />
            </span>
          </p>
          <p className="app-save-actions">
            <span className="app-button" data-kind="ghost">
              {popup.never}
            </span>
            <span className="app-button">{popup.later}</span>
            <span className="app-button" data-kind="primary">
              {popup.save}
            </span>
          </p>
        </div>
      </div>
    </Card>
  );
}

function Saver() {
  const { saver } = useI18n().t.features;
  const hues = [212, 140, 28, 300];
  return (
    <Card title={saver.title} text={saver.text} className={WIDE}>
      <div aria-hidden="true" className="app app-piece">
        <div className="app-strip app-strip-piece">
          {saver.tabs.map((name, index) => {
            const playing = index === saver.tabs.length - 1;
            return (
              <span key={name} className="app-tab" data-asleep={!playing || undefined} data-on={playing || undefined}>
                <span className="app-site">
                  <span className="app-letter" style={{ "--hue": hues[index] } as CSSProperties}>
                    {name.slice(0, 1)}
                  </span>
                </span>
                <span className="app-tab-name">{name}</span>
                {playing && <Icon name="sound" className="app-icon app-sound" />}
              </span>
            );
          })}
          <span className="app-pill">
            <Icon name="moon" className="app-icon" />
            {rich(saver.asleep, { count: (count) => <b>{count}</b> })}
          </span>
        </div>
        <p className="app-group">{saver.group}</p>
        <ul className="app-card">
          {saver.choices.map((choice, index) => (
            <li key={choice} className="app-choice" data-on={index === 1 || undefined}>
              <span>{choice}</span>
            </li>
          ))}
        </ul>
      </div>
    </Card>
  );
}

/** The saved workspaces of the panel, and a site with a window of its own. */
function Spaces() {
  const { spaces } = useI18n().t.features;
  return (
    <Card title={spaces.title} text={spaces.text} className={NARROW}>
      <ul aria-label={spaces.group} className="app app-piece app-card">
        {spaces.names.map((name, index) => (
          <li key={name} className="app-rules">
            {name}
            <small>{fill(spaces.tabs, { count: String(spaces.counts[index]) })}</small>
          </li>
        ))}
        <li className="app-rules">
          {spaces.app}
          <small>{spaces.appNote}</small>
        </li>
      </ul>
    </Card>
  );
}

/** Two copies of one page, line by line. */
function Machine() {
  const { machine } = useI18n().t.features;
  const [before, after] = machine.when;
  return (
    <Card title={machine.title} text={machine.text} className={WIDE}>
      <div className="app app-piece app-card">
        <p className="app-rules">
          {machine.site}
          <small>
            {before} / {after}
          </small>
        </p>
        <ul className="app-diff">
          <li>
            <small>{machine.removed}</small>
            <del>{machine.before}</del>
          </li>
          <li>
            <small>{machine.added}</small>
            <ins>{machine.after}</ins>
          </li>
          <li>
            <span />
            {machine.same}
          </li>
        </ul>
      </div>
      <p className="mt-3 text-xs text-soft">{machine.note}</p>
    </Card>
  );
}

function Themes() {
  const { t } = useI18n();
  const { themes } = t.features;
  const names = t.app.themes;
  const [picked, setPicked] = useState<ThemeId>("nord-dark");
  const palette = THEMES.find(({ id }) => id === picked) ?? THEMES[0];
  return (
    <Card title={themes.title} text={themes.text} className={NARROW}>
      <fieldset>
        <legend className="sr-only">{themes.group}</legend>
        <div className="app app-piece" data-app-theme={picked}>
          <ThemePreview palette={palette} wide />
        </div>
        <p aria-hidden="true" className="mt-2 text-sm">
          {names[picked]}
        </p>
        <div className="mt-2 grid grid-cols-6 gap-2">
          {THEMES.map(({ id, bg, ink, accent }) => (
            <label key={id} className="theme-dot" style={{ background: bg, color: ink }} title={names[id]}>
              <input
                type="radio"
                name="theme"
                aria-label={names[id]}
                checked={id === picked}
                onChange={() => setPicked(id)}
              />
              <i style={{ background: accent }} />
            </label>
          ))}
        </div>
      </fieldset>
    </Card>
  );
}
