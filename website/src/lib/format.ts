import type { Locale } from "./locales";

const MEGABYTE: Record<Locale, string> = { en: "MB", "pt-BR": "MB", fr: "Mo", ru: "МБ", tr: "MB", hi: "MB" };

/** 389 -> "389 MB", with the unit as the language writes it. */
export function megabytes(value: number, locale: Locale, digits = 0): string {
  return `${new Intl.NumberFormat(locale, { maximumFractionDigits: digits }).format(value)} ${MEGABYTE[locale]}`;
}

/** Bytes in MB, as GitHub and Windows count them: 2346300 -> "2.2 MB". */
export function fileSize(bytes: number, locale: Locale): string {
  return megabytes(bytes / 1024 ** 2, locale, 1);
}

export function wholeNumber(value: number, locale: Locale): string {
  return new Intl.NumberFormat(locale, { maximumFractionDigits: 0 }).format(value);
}

/** 389.2 to 199.8 -> "−48%". Rounded down: it never says more than what was measured. */
export function change(from: number, to: number, locale: Locale): string {
  const percent = Math.floor((1 - to / from) * 100) / 100;
  return `−${new Intl.NumberFormat(locale, { style: "percent" }).format(percent)}`;
}
