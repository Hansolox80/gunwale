/** The themes of the browser, in the order of its Settings, with the colours of their previews (ui/pages/pages.css). */
export const THEMES = [
  { id: "default-dark", bg: "#0e1116", tab: "#1b2029", field: "#13171f", ink: "#eef1f6", accent: "#5e8bff" },
  { id: "oled-black", bg: "#000000", tab: "#13151a", field: "#0c0d10", ink: "#f2f4f8", accent: "#5e8bff" },
  { id: "graphite", bg: "#161719", tab: "#26292d", field: "#202225", ink: "#f0f1f3", accent: "#5e8bff" },
  { id: "midnight", bg: "#0a0f1a", tab: "#172136", field: "#121a2b", ink: "#edf2fc", accent: "#5e8bff" },
  { id: "nord-dark", bg: "#242933", tab: "#353c4a", field: "#2e3440", ink: "#eceff4", accent: "#88c0d0" },
  { id: "catppuccin-mocha", bg: "#181825", tab: "#252638", field: "#1e1e2e", ink: "#cdd6f4", accent: "#cba6f7" },
  { id: "tokyo-night", bg: "#16161e", tab: "#202333", field: "#1a1b26", ink: "#c0caf5", accent: "#7aa2f7" },
  { id: "rose-pine", bg: "#191724", tab: "#252236", field: "#1f1d2e", ink: "#e0def4", accent: "#c4a7e7" },
  { id: "warm-charcoal", bg: "#171514", tab: "#272320", field: "#201d1b", ink: "#f0eae2", accent: "#e0a872" },
  { id: "gruvbox-dark", bg: "#1d2021", tab: "#32302f", field: "#282828", ink: "#ebdbb2", accent: "#fe8019" },
  { id: "everforest-dark", bg: "#232a2e", tab: "#343f44", field: "#2d353b", ink: "#d3c6aa", accent: "#a7c080" },
  { id: "dracula", bg: "#21222c", tab: "#303241", field: "#282a36", ink: "#f8f8f2", accent: "#bd93f9" },
  { id: "high-contrast-dark", bg: "#000000", tab: "#141414", field: "#0a0a0a", ink: "#ffffff", accent: "#ffe600" },
  { id: "clean-light", bg: "#f1f3f6", tab: "#ffffff", field: "#ffffff", ink: "#14171f", accent: "#5e8bff" },
  { id: "catppuccin-latte", bg: "#e6e9ef", tab: "#fcfdfe", field: "#f8f9fc", ink: "#4c4f69", accent: "#8839ef" },
  { id: "rose-pine-dawn", bg: "#f2e9e1", tab: "#fffdf9", field: "#fffaf3", ink: "#575279", accent: "#907aa9" },
  { id: "solarized-light", bg: "#eee8d5", tab: "#fffdf6", field: "#fffbef", ink: "#073642", accent: "#268bd2" },
  { id: "high-contrast-light", bg: "#ffffff", tab: "#ffffff", field: "#ffffff", ink: "#000000", accent: "#0037da" },
] as const;

export type ThemeId = (typeof THEMES)[number]["id"];
export type Palette = Pick<(typeof THEMES)[number], "bg" | "tab" | "field" | "ink" | "accent">;

export const LIGHT: readonly ThemeId[] = ["clean-light", "catppuccin-latte", "rose-pine-dawn", "solarized-light", "high-contrast-light"];
