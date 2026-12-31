export type Theme = "dark" | "light";

/** `--page` of src/styles.css in each theme, for the bar that phones draw around the page. */
export const THEME_COLORS: Record<Theme, string> = { dark: "#0b0e14", light: "#f8fafc" };
