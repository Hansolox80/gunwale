/*
  Last step of `npm run build`. Vite left one empty page in dist/index.html;
  this writes every page of the site as finished HTML, in each language, so it
  opens at once, works without JavaScript and answers 200 on any host for
  static files:

    index.html                          /
    privacy.html, privacy/index.html    /privacy and /privacy/
    supporters.html, …                  /supporters, like /privacy
    pt-br/index.html                    /pt-br/
    pt-br/privacy.html, …               /pt-br/privacy and /pt-br/privacy/
    404.html                            any other address

  It also writes sitemap.xml, and adds the security policy to _headers.
*/
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { pathToFileURL } from "node:url";

const SITE = "https://gunwale.site";
const root = resolve(import.meta.dirname, "..");
const dist = join(root, "dist");
const ssr = join(root, ".ssr");

const { render, addressOf, LOCALES, NEWEST } = await import(pathToFileURL(join(ssr, "entry-server.js")).href);
const locales = LOCALES.map(({ id }) => id);
const template = readFileSync(join(dist, "index.html"), "utf8");
const manifest = JSON.parse(readFileSync(join(dist, ".vite/manifest.json"), "utf8"));

const escape = (text) => text.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

const fonts = [...new Set(Object.values(manifest).flatMap(({ assets = [] }) => assets))].filter((file) =>
  file.endsWith(".woff2"),
);
/** Files with letters that only one language has: only its pages ask for them early. */
const ONLY_FOR = { cyrillic: "ru", turkish: "tr" };
const isNeeded = (file, locale) => Object.entries(ONLY_FOR).every(([name, only]) => !file.includes(name) || locale === only);

const VIEWS = { home: "src/pages/Home.tsx", privacy: "src/pages/Privacy.tsx", supporters: "src/pages/Supporters.tsx", notFound: "src/pages/NotFound.tsx" };

/** A file that the page loads and everything that this file imports. */
function chunksOf(source, found = new Set()) {
  const chunk = manifest[source];
  if (!chunk) throw new Error(`${source} is not in the manifest`);
  if (found.has(chunk)) return found;
  found.add(chunk);
  for (const other of chunk.imports ?? []) chunksOf(other, found);
  return found;
}

/**
 * What a page needs besides the main script and its styles: the browser asks for
 * all of it at once, instead of finding one file inside another.
 */
function filesOf(page, locale) {
  const sources = [VIEWS[page], `src/locales/${locale}/site.json`];
  if (page !== "notFound") sources.push(`src/locales/${locale}/${page}.json`);
  const chunks = [...new Set(sources.flatMap((source) => [...chunksOf(source)]))].filter(({ isEntry }) => !isEntry);
  return [
    ...fonts
      .filter((file) => isNeeded(file, locale))
      .map((file) => `<link rel="preload" href="/${file}" as="font" type="font/woff2" crossorigin>`),
    ...chunks.map(({ file }) => `<link rel="modulepreload" crossorigin href="/${file}">`),
  ];
}

/** Its own styles come after the ones of the whole site, which Vite wrote in the template. */
const stylesOf = (page) =>
  [...chunksOf(VIEWS[page])]
    .filter(({ isEntry }) => !isEntry)
    .flatMap(({ css = [] }) => css)
    .map((file) => `<link rel="stylesheet" crossorigin href="/${file}">`);

/** The picture for shared links, with the words of the page's language. */
const pictureOf = (locale) => `${SITE}/og${locale === locales[0] ? "" : `-${locale.toLowerCase()}`}.png`;

const OG_LOCALES = { en: "en_US", "pt-BR": "pt_BR", fr: "fr_FR", ru: "ru_RU", tr: "tr_TR", hi: "hi_IN" };

const softwareIn = (locale, description) => ({
  "@context": "https://schema.org",
  "@type": "SoftwareApplication",
  name: "Gunwale",
  description,
  inLanguage: locale,
  url: SITE + addressOf("home", locale),
  image: pictureOf(locale),
  applicationCategory: "BrowserApplication",
  operatingSystem: "Windows 10, Windows 11, Linux, macOS",
  softwareVersion: NEWEST.current.tag.replace(/^v/, ""),
  downloadUrl: `${SITE + addressOf("home", locale)}#downloads`,
  releaseNotes: NEWEST.current.url,
  license: "https://opensource.org/license/mit",
  offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
  sameAs: "https://github.com/Hansolox80/gunwale",
});

/** The same page in every language, for search engines. Whoever speaks none of them gets the first. */
const alternatesOf = (page) => [
  ...locales.map((locale) => ({ language: locale, url: SITE + addressOf(page, locale) })),
  { language: "x-default", url: SITE + addressOf(page, locales[0]) },
];

function headOf(page, locale, { title, description, imageAlt }) {
  const tags = [
    `<title>${escape(title)}</title>`,
    `<meta name="description" content="${escape(description)}">`,
    ...filesOf(page, locale),
  ];
  if (page === "notFound") return [...tags, '<meta name="robots" content="noindex">'];
  const url = SITE + addressOf(page, locale);
  tags.push(
    `<link rel="canonical" href="${url}">`,
    ...alternatesOf(page).map((other) => `<link rel="alternate" hreflang="${other.language}" href="${other.url}">`),
    '<meta property="og:type" content="website">',
    '<meta property="og:site_name" content="Gunwale">',
    `<meta property="og:title" content="${escape(title)}">`,
    `<meta property="og:description" content="${escape(description)}">`,
    `<meta property="og:url" content="${url}">`,
    `<meta property="og:image" content="${pictureOf(locale)}">`,
    '<meta property="og:image:width" content="1200">',
    '<meta property="og:image:height" content="630">',
    `<meta property="og:image:alt" content="${escape(imageAlt)}">`,
    `<meta property="og:locale" content="${OG_LOCALES[locale]}">`,
    ...locales
      .filter((other) => other !== locale)
      .map((other) => `<meta property="og:locale:alternate" content="${OG_LOCALES[other]}">`),
    '<meta name="twitter:card" content="summary_large_image">',
  );
  if (page === "home") {
    tags.push(`<script type="application/ld+json">${JSON.stringify(softwareIn(locale, description))}</script>`);
  }
  return tags;
}

/** Only the site's own files, the script in <head> and GitHub's API. Nothing else can load, even by mistake. */
const POLICY = (() => {
  const boot = /<script>([\s\S]*?)<\/script>/.exec(template)?.[1];
  if (!boot) throw new Error("The script of src/boot.js is not in the page");
  const hash = createHash("sha256").update(boot).digest("base64");
  return [
    "default-src 'none'",
    `script-src 'self' 'sha256-${hash}'`,
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data:",
    "font-src 'self'",
    "connect-src 'self' https://api.github.com",
    "manifest-src 'self'",
    "base-uri 'none'",
    "form-action 'none'",
  ].join("; ");
})();

function put(html, mark, value) {
  if (!html.includes(mark)) throw new Error(`${mark} is not in dist/index.html`);
  return html.replace(mark, () => value);
}

async function write(page, locale, files) {
  const rendered = await render(page, locale);
  let html = put(template, '<html lang="en" data-page="home"', `<html lang="${locale}" data-page="${page}"`);
  html = put(html, "<!--csp-->", `<meta http-equiv="Content-Security-Policy" content="${POLICY}">`);
  html = put(html, "<!--head-->", headOf(page, locale, rendered).join("\n  "));
  html = put(html, "</head>", `${stylesOf(page).map((tag) => `  ${tag}\n`).join("")}</head>`);
  html = put(html, "<!--app-->", rendered.html);
  for (const file of files) {
    mkdirSync(dirname(join(dist, file)), { recursive: true });
    writeFileSync(join(dist, file), html);
  }
}

for (const locale of locales) {
  const folder = addressOf("home", locale).slice(1);
  await write("home", locale, [`${folder}index.html`]);
  await write("privacy", locale, [`${folder}privacy.html`, `${folder}privacy/index.html`]);
  await write("supporters", locale, [`${folder}supporters.html`, `${folder}supporters/index.html`]);
}
await write("notFound", locales[0], ["404.html"]);

// The day of the build for the home page. The policy has a date of its own in the page.
const policyDate = /<time dateTime="([\d-]+)"/i.exec(readFileSync(join(dist, "privacy.html"), "utf8"))?.[1];
if (!policyDate) throw new Error("The privacy policy has no date");
const today = new Date().toISOString().slice(0, 10);
const changed = { home: today, privacy: policyDate, supporters: today };
const entries = Object.entries(changed).flatMap(([page, date]) =>
  locales.map(
    (locale) => `  <url>
    <loc>${SITE + addressOf(page, locale)}</loc>
    <lastmod>${date}</lastmod>
${alternatesOf(page)
  .map((other) => `    <xhtml:link rel="alternate" hreflang="${other.language}" href="${other.url}"/>`)
  .join("\n")}
  </url>`,
  ),
);
writeFileSync(
  join(dist, "sitemap.xml"),
  `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">
${entries.join("\n")}
</urlset>
`,
);

// The same policy as in the pages, and one rule that only works as a header.
appendFileSync(join(dist, "_headers"), `\n/*\n  Content-Security-Policy: ${POLICY}; frame-ancestors 'none'\n`);

rmSync(join(dist, ".vite"), { recursive: true });
rmSync(ssr, { recursive: true });

// What the site weighs, file by file.
const kb = (bytes) => (bytes / 1024).toFixed(1).padStart(8);
let total = 0;
console.log(`\n${"dist/".padEnd(46)}${"KB".padStart(8)}${"gzip".padStart(8)}${"brotli".padStart(8)}`);
for (const entry of readdirSync(dist, { recursive: true, withFileTypes: true })) {
  if (!entry.isFile()) continue;
  const path = join(entry.parentPath, entry.name);
  const data = readFileSync(path);
  total += data.length;
  console.log(
    relative(dist, path).padEnd(46) + kb(data.length) + kb(gzipSync(data, { level: 9 }).length) + kb(brotliCompressSync(data).length),
  );
}
console.log(`${"total".padEnd(46)}${kb(total)}`);
