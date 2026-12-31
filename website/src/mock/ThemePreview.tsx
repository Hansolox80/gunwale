import type { CSSProperties } from "react";
import type { Palette } from "./themes";

/** The miniature browser on the theme cards of the Settings (`.tp-*` in ui/pages/pages.css). */
export function ThemePreview({ palette, wide = false }: { palette: Palette; wide?: boolean }) {
  const width = wide ? 357 : 173;
  const colours = {
    "--tp-bg": palette.bg,
    "--tp-border": `color-mix(in srgb, ${palette.ink} 11%, transparent)`,
  } as CSSProperties;
  return (
    <svg
      aria-hidden="true"
      className="app-preview"
      data-wide={wide || undefined}
      viewBox={`0 0 ${width} 64`}
      preserveAspectRatio="xMidYMid slice"
      style={colours}
    >
      <circle cx="9.5" cy="14" r="2.3" fill="#ff5f57" />
      <circle cx="17" cy="14" r="2.3" fill="#febc2e" />
      <circle cx="24.5" cy="14" r="2.3" fill="#28c840" />
      <rect x="32.5" y="6.5" width="69" height="15" rx="4" fill={palette.tab} stroke="var(--tp-border)" />
      <rect x="37.5" y="11.5" width="5" height="5" rx="1.5" fill={palette.accent} />
      <g stroke={palette.ink} strokeLinecap="round" fill="none">
        <path d="M48.5 14h37" strokeWidth="3" opacity=".42" />
        <path d="m91.5 12 4 4m0-4-4 4M109.5 11v6M106.5 14h6" opacity=".45" />
        <path d="m11.5 41-2.5 2.5 2.5 2.5m7-5 2.5 2.5-2.5 2.5" strokeWidth="1.2" opacity=".45" />
        <g opacity=".45" transform={`translate(${width - 173})`}>
          <circle cx="153.5" cy="43.5" r="2.3" strokeWidth="1.1" />
          <path d="M160.5 41.5h5.5m-5.5 4h5.5" strokeWidth="1.1" />
        </g>
      </g>
      <path d={`M0 25.5h${width}`} stroke="var(--tp-border)" />
      <rect x="27" y="37.5" width={width - 55} height="12" rx="6" fill={palette.field} stroke="var(--tp-border)" />
    </svg>
  );
}
