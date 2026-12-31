import type { Locale } from "./lib/locales.ts";

/**
 * The time zones of the country where nearly everyone speaks each language.
 * src/boot.js uses them to tell where the visitor is without asking any server.
 * Hindi has none: in India many people read English or another language, so it
 * opens only for a browser set to Hindi.
 */
export const ZONES: Record<Locale, string[]> = {
  en: [],
  "pt-BR": zones(
    "America/",
    "Araguaina Bahia Belem Boa_Vista Campo_Grande Cuiaba Eirunepe Fortaleza Maceio Manaus Noronha Porto_Velho Recife Rio_Branco Santarem Sao_Paulo",
  ),
  fr: [
    "Europe/Paris",
    "Indian/Reunion",
    ...zones("America/", "Cayenne Guadeloupe Martinique Miquelon"),
    ...zones("Pacific/", "Noumea Tahiti"),
  ],
  ru: [
    ...zones("Europe/", "Astrakhan Kaliningrad Kirov Moscow Samara Saratov Ulyanovsk Volgograd"),
    ...zones(
      "Asia/",
      "Anadyr Barnaul Chita Irkutsk Kamchatka Khandyga Krasnoyarsk Magadan Novokuznetsk Novosibirsk Omsk Sakhalin Srednekolymsk Tomsk Ust-Nera Vladivostok Yakutsk Yekaterinburg",
    ),
  ],
  tr: ["Europe/Istanbul", "Asia/Istanbul"],
  hi: [],
};

function zones(area: string, cities: string): string[] {
  return cities.split(" ").map((city) => area + city);
}
