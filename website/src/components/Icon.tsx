import type { SVGProps } from "react";

/** Icons of the browser itself (ui/chrome/index.html), drawn on 16 x 16. */
const PATHS = {
  plus: "M8 3.5v9M3.5 8h9",
  heart: "M8 13.2S2.3 10 2.3 6.2a2.9 2.9 0 0 1 5.7-.9 2.9 2.9 0 0 1 5.7.9c0 3.8-5.7 7-5.7 7Z",
  close: "m4.5 4.5 7 7m0-7-7 7",
  check: "m3.5 8.5 3 3 6-6.5",
  menu: "M2.5 4.5h11M2.5 8h11M2.5 11.5h11",
  moon: "M13 9.6A5.5 5.5 0 0 1 6.4 3a5.5 5.5 0 1 0 6.6 6.6Z",
  sun: "M8 5.2a2.8 2.8 0 1 0 0 5.6 2.8 2.8 0 0 0 0-5.6ZM8 1.5v1.3M8 13.2v1.3M1.5 8h1.3M13.2 8h1.3M3.4 3.4l.9.9M11.7 11.7l.9.9M3.4 12.6l.9-.9M11.7 4.3l.9-.9",
  swap: "M3 5.5h9.5M10 3l2.5 2.5L10 8M13 10.5H3.5M6 8l-2.5 2.5L6 13",
  back: "M10 3.5 5.5 8l4.5 4.5",
  forward: "m6 3.5 4.5 4.5L6 12.5",
  down: "m3.5 6 4.5 4.5L12.5 6",
  reload: "M12.8 6.2A5 5 0 1 0 13 9M13 3v3.4H9.6",
  lock: "M5.4 7.2h5.2A1.4 1.4 0 0 1 12 8.6v3.2a1.4 1.4 0 0 1-1.4 1.4H5.4A1.4 1.4 0 0 1 4 11.8V8.6a1.4 1.4 0 0 1 1.4-1.4ZM5.8 7.2V5.6a2.2 2.2 0 0 1 4.4 0v1.6",
  search: "M7.2 3a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 0 0 0-8.4ZM10.4 10.4l3 3",
  shield: "M8 2.3 3.3 4.1v3.6c0 3 2 5.2 4.7 6 2.7-.8 4.7-3 4.7-6V4.1Z",
  star: "m8 2.6 1.6 3.4 3.7.4-2.8 2.5.8 3.7L8 10.7l-3.3 1.9.8-3.7-2.8-2.5 3.7-.4Z",
  tabSearch: "M4.5 3h7a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM5.5 7.2 8 9.7l2.5-2.5",
  download: "M8 3v7M5 7.4 8 10.4l3-3M3.5 12.8h9",
  private:
    "M2 7.5h12M4.3 7.5 5.4 3.5h5.2l1.1 4M7.2 11.2h1.6M5.2 9.2a2 2 0 1 0 0 4 2 2 0 0 0 0-4ZM10.8 9.2a2 2 0 1 0 0 4 2 2 0 0 0 0-4Z",
  stats: "M3 13h10M4.8 13V8.5M8 13V5M11.2 13V6.8",
  key: "M5.4 5.4a2.6 2.6 0 1 0 0 5.2 2.6 2.6 0 0 0 0-5.2ZM8 8h5.5M11.5 8v2.2M13.5 8v1.6",
  eye: "M1.8 8S4 3.8 8 3.8 14.2 8 14.2 8 12 12.2 8 12.2 1.8 8 1.8 8ZM8 6.2a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6Z",
  sound: "M3 6.2v3.6h2.2L8.4 12.4V3.6L5.2 6.2ZM10.6 6a2.8 2.8 0 0 1 0 4M12.3 4.2a5.3 5.3 0 0 1 0 7.6",
  warning: "M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11ZM8 5.2v3.3M8 10.8v.01",
  copy: "M6.5 5.5h5a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-5a1 1 0 0 1-1-1v-6a1 1 0 0 1 1-1ZM3.5 10.5v-7a1 1 0 0 1 1-1h5",
} as const;

export type IconName = keyof typeof PATHS;

interface IconProps extends SVGProps<SVGSVGElement> {
  name: IconName;
}

export function Icon({ name, className = "size-4", ...rest }: IconProps) {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
      {...rest}
    >
      <path d={PATHS[name]} />
    </svg>
  );
}

export function GitHubIcon({ className = "size-4" }: { className?: string }) {
  return (
    <svg viewBox="3 3 30 30" fill="currentColor" aria-hidden="true" className={className}>
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M18 3C9.71 3 3 9.71 3 18c0 6.64 4.3 12.26 10.26 14.25.75.14 1.03-.33 1.03-.72 0-.36-.02-1.54-.02-2.8-3.77.69-4.74-.92-5.04-1.76-.17-.43-.9-1.76-1.54-2.12-.52-.28-1.27-.97-.02-.99 1.18-.02 2.02 1.09 2.3 1.54 1.35 2.27 3.51 1.63 4.37 1.24.13-.97.52-1.63.95-2-3.34-.38-6.84-1.67-6.84-7.42 0-1.63.58-2.98 1.54-4.03-.15-.38-.68-1.91.15-3.97 0 0 1.26-.4 4.13 1.54a14.4 14.4 0 0 1 3.75-.51c1.27 0 2.55.17 3.75.51 2.87-1.95 4.13-1.54 4.13-1.54.83 2.06.3 3.59.15 3.97.96 1.05 1.54 2.38 1.54 4.03 0 5.77-3.52 7.04-6.87 7.42.54.47 1.01 1.37 1.01 2.78 0 2.01-.02 3.62-.02 4.13 0 .4.28.88 1.03.72A15.02 15.02 0 0 0 33 18c0-8.29-6.71-15-15-15Z"
      />
    </svg>
  );
}
