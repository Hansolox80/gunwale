import { Icon } from "../components/Icon";
import { SmallShip } from "../components/Ship";
import { useI18n } from "../lib/i18n";
import { useTheme } from "../lib/system";
import { ThemePreview } from "./ThemePreview";
import { LIGHT, type ThemeId, THEMES } from "./themes";

/** Accent colours of ui/pages/settings.js, and the wheel that opens the colour picker. */
const ACCENTS = [
  "#5e8bff",
  "#8b7bff",
  "#c678dd",
  "#ff6b8b",
  "#f0625f",
  "#ff8a4c",
  "#f5a524",
  "#4cc38a",
  "#2ec4b6",
  "#9aa4b2",
  "conic-gradient(#ff6b8b, #f5a524, #4cc38a, #2ec4b6, #5e8bff, #c678dd, #ff6b8b)",
];

interface Props {
  theme: ThemeId | undefined;
  onTheme: (theme: ThemeId) => void;
}

/** Settings with a word in the search field: results on the left, Appearance on the right. */
export function Settings({ theme, onTheme }: Props) {
  const { app } = useI18n().t;
  const siteTheme = useTheme();
  const selected = theme ?? (siteTheme === "light" ? "clean-light" : "default-dark");
  const custom = THEMES.find(({ id }) => id === selected) ?? THEMES[0];

  return (
    <div className="app-settings">
      <div className="app-sidebar">
        <p className="app-sidebar-title">
          <SmallShip />
          {app.settings}
        </p>
        <p className="app-find">
          <Icon name="search" className="app-icon" />
          {app.query}
          <Icon name="close" className="app-icon" />
        </p>
        <ul className="app-results">
          {app.results.map(([name, section]) => (
            <li key={name}>
              {name}
              <small>{section}</small>
            </li>
          ))}
        </ul>
      </div>
      <div className="app-page">
        <h4>{app.appearance}</h4>
        <h5>{app.themeGroup}</h5>
        <div className="app-card">
          <div className="app-row">
            {app.mode}
            <span className="app-segments">
              {app.modes.map((mode, index) => (
                <span key={mode} data-on={index === (LIGHT.includes(selected) ? 1 : 0) || undefined}>
                  {mode}
                </span>
              ))}
            </span>
          </div>
          <div className="app-themes">
            {app.theme}
            <div className="app-theme-grid">
              {THEMES.map((palette) => (
                <span
                  key={palette.id}
                  className="app-theme"
                  data-on={palette.id === selected || undefined}
                  onClick={() => onTheme(palette.id)}
                >
                  <ThemePreview palette={palette} />
                  {app.themes[palette.id]}
                </span>
              ))}
              <span className="app-theme" data-wide="">
                <ThemePreview palette={custom} wide />
                {app.custom}
              </span>
            </div>
          </div>
          <div className="app-row">
            <span>
              {app.accent}
              <small>{app.accentHint}</small>
            </span>
            <span className="app-swatches">
              {ACCENTS.map((color) => (
                <i key={color} style={{ background: color }} />
              ))}
            </span>
          </div>
          <Choices name={app.corners} choices={app.cornerChoices} />
          <Choices name={app.borders} choices={app.borderChoices} />
        </div>
      </div>
    </div>
  );
}

function Choices({ name, choices }: { name: string; choices: string[] }) {
  return (
    <div className="app-row">
      {name}
      <span className="app-segments">
        {choices.map((choice, index) => (
          <span key={choice} data-on={index === 1 || undefined}>
            {choice}
          </span>
        ))}
      </span>
    </div>
  );
}
