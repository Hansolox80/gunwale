/*
  Draws the pictures for shared links (1200 × 630), one for each language, from
  the built pages: the logo, the title of the home page and the window below it.

    npm run build && node scripts/og.mjs && npm run build

  The second build copies the new pictures into dist/. Needs Playwright, which
  is not a dependency of the site: `npm i -g playwright` once.
*/
import { createRequire } from "node:module";
import { join, resolve } from "node:path";
import { serve } from "./serve.mjs";

const { chromium } = createRequire(import.meta.url)("playwright");
const root = resolve(import.meta.dirname, "..");
const LOCALES = ["en", "pt-BR", "fr", "ru", "tr", "hi"];

const server = await serve(join(root, "dist"));
const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1200, height: 630 }, colorScheme: "dark", timezoneId: "UTC", locale: "en-US" });

for (const locale of LOCALES) {
  const page = await context.newPage();
  const path = locale === "en" ? "/" : `/${locale.toLowerCase()}/`;
  // Without this, a first visit to "/" may go to another language.
  await page.addInitScript(() => localStorage.setItem("language", "en"));
  await page.route("https://api.github.com/**", (route) => route.abort());
  await page.goto(server.url + path, { waitUntil: "networkidle" });
  await page.addStyleTag({
    content: `
      header, section[aria-labelledby="title"] > .wrap:first-child > p:first-child, h1#title + div, .scene [role="tablist"] { display: none !important }
      section[aria-labelledby="title"] { padding-top: 49px !important }
      .og-brand { display: flex; align-items: center; gap: 10px; font: 600 30px/1 var(--font-display, system-ui) }
      .og-brand img { width: 44px; height: 44px }
      h1#title { margin-top: 38px !important; line-height: 1.12 !important; max-width: none !important }
      .scene { margin-top: 44px !important }
      *, *::before, *::after { animation: none !important; transition: none !important }`,
  });
  await page.evaluate(() => {
    const title = document.getElementById("title");
    const brand = document.createElement("div");
    brand.className = "og-brand";
    brand.innerHTML = '<img src="/favicon.svg" alt="">Gunwale';
    title.before(brand);
    // The largest size at which each of the two sentences stays on one or two lines and all of it in place.
    for (let size = 68; size >= 40; size -= 2) {
      title.style.setProperty("font-size", `${size}px`, "important");
      if (title.scrollWidth <= title.clientWidth && title.offsetHeight <= size * 1.12 * 2 + 4) break;
    }
  });
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(300);
  const name = locale === "en" ? "og.png" : `og-${locale.toLowerCase()}.png`;
  await page.screenshot({ path: join(root, "public", name) });
  await page.close();
  console.log(name);
}

await browser.close();
server.close();
