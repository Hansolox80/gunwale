import { GitHubIcon, Icon } from "../components/Icon";
import { Ship } from "../components/Ship";
import { useI18n } from "../lib/i18n";
import { displayVersion, useReleases } from "../lib/releases";

/** The New Tab page as it opens for the first time (ui/chrome/ntp.js). */
export function NewTab() {
  const { app } = useI18n().t;
  const { current } = useReleases().main;
  return (
    <>
      <p className="app-favorites">{app.noBookmarks}</p>
      <div className="app-newtab">
        <p className="app-brand">
          <Ship />
          Gunwale
          <small>{displayVersion(current)}</small>
        </p>
        <p className="app-search">
          <Icon name="search" className="app-icon" />
          {app.search}
          <small>Ctrl+K</small>
        </p>
        <div className="app-links">
          <header>
            <span>{app.quickLinks}</span>
            <span>{app.edit}</span>
          </header>
          <ul>
            <li>
              <span className="app-plate">
                <Wikipedia />
              </span>
              <span>Wikipedia</span>
            </li>
            <li>
              <span className="app-plate">
                <GitHubIcon className="" />
              </span>
              <span>GitHub</span>
            </li>
            <li>
              <span className="app-plate">
                <svg viewBox="0 0 36 36">
                  <rect x="2" y="7" width="32" height="22" rx="6" fill="#ff0000" />
                  <path d="M15 13.2v9.6l8.6-4.8-8.6-4.8Z" fill="#ffffff" />
                </svg>
              </span>
              <span>YouTube</span>
            </li>
            <li>
              <span className="app-plate">
                <svg viewBox="0 0 36 36">
                  <rect width="36" height="36" rx="6" fill="#ff6600" />
                  <path d="M11.6 9.5h3.1l3.3 7.6 3.3-7.6h3.1l-5 10.6v6.4h-2.8v-6.4l-5-10.6Z" fill="#ffffff" />
                </svg>
              </span>
              <span>Hacker News</span>
            </li>
            <li data-add="">
              <span className="app-plate">
                <Icon name="plus" className="" />
              </span>
              <span>{app.addShortcut}</span>
            </li>
          </ul>
        </div>
      </div>
    </>
  );
}

/** assets/icons/quicklinks/wikipedia.svg */
function Wikipedia() {
  return (
    <svg viewBox="0 0 36 36">
      <rect width="36" height="36" rx="8" fill="#ffffff" />
      <path
        fill="#14171f"
        d="M13.2 25.69 9.23 12.03Q9.06 11.56 8.78 11.4Q8.49 11.25 8.19 11.23Q7.88 11.22 7.61 11.2Q7.39 11.18 7.31 11.11Q7.23 11.04 7.23 10.8Q7.23 10.69 7.32 10.47Q7.42 10.26 7.59 10.26H13.12Q13.31 10.26 13.4 10.47Q13.49 10.69 13.49 10.8Q13.49 11.16 13.13 11.2Q12.47 11.25 11.94 11.26Q11.42 11.28 11.42 11.56Q11.42 11.59 11.44 11.67L14.4 22.43L18.02 10.47H19.18L23 22.47L25.88 11.67Q25.9 11.64 25.9 11.59Q25.9 11.37 25.61 11.31Q25.33 11.25 24.9 11.23Q24.47 11.22 24 11.2Q23.65 11.16 23.65 10.8Q23.65 10.69 23.74 10.47Q23.83 10.26 24.02 10.26H28.8Q28.98 10.26 29.07 10.47Q29.16 10.69 29.16 10.8Q29.16 11.04 29.08 11.11Q29 11.18 28.77 11.2Q28.52 11.22 28.19 11.23Q27.86 11.23 27.58 11.39Q27.3 11.55 27.15 12.03L23.15 25.69H21.82L18.02 14.26L14.52 25.69Z"
      />
    </svg>
  );
}
