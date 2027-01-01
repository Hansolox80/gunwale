# gunwale.site

The official website of Gunwale, made with Vite, React, TypeScript and Tailwind CSS and built into plain files. It has no trackers, no cookies, and no fonts or scripts from other servers. Its only request to another address asks GitHub's public API for the latest releases.

## Run it

Needs Node.js 22.12 or newer.

```sh
npm ci
npm run dev       # http://localhost:5173, reloads as you edit
npm run build     # checks the types, writes dist/ and prints the size of each file
npm run preview   # serves dist/ on http://localhost:4173
```

The build writes every page in every language as finished HTML, so each address opens directly on any host for static files, also without JavaScript. It also writes `sitemap.xml` and adds the security policy (CSP) to `_headers`.

| Language | Home | Privacy policy | Supporters |
|---|---|---|---|
| English | `/` | `/privacy` | `/supporters` |
| Portuguese (Brazil) | `/pt-br/` | `/pt-br/privacy` | `/pt-br/supporters` |
| French | `/fr/` | `/fr/privacy` | `/fr/supporters` |
| Russian | `/ru/` | `/ru/privacy` | `/ru/supporters` |
| Turkish | `/tr/` | `/tr/privacy` | `/tr/supporters` |
| Hindi | `/hi/` | `/hi/privacy` | `/hi/supporters` |

Wrong addresses get `404.html`, in the visitor's language.

## Screenshots

Until there are real ones, the showcase draws the browser window in HTML. Put a file in `public/screenshots/` and it takes the place of the drawing at the next build, one view at a time. The code doesn't change.

| View | Dark theme | Light theme |
|---|---|---|
| New tab | `new-tab-dark.webp` | `new-tab-light.webp` |
| Settings and search | `settings-dark.webp` | `settings-light.webp` |
| Split View | `split-view-dark.webp` | `split-view-light.webp` |
| Privacy and shield | `shield-dark.webp` | `shield-light.webp` |

- **Size:** 2560 × 1640 px, which is the default Gunwale window (1280 × 820) at 200%. 1280 × 820 px works too, but looks soft on sharp screens. Keep this shape for all of them, or the page moves when the view changes.
- **Content:** only the window, with its own top bar and without the desktop around it. The site adds the rounded corners, the line and the shadow.
- **Format:** `.webp`, `.avif`, `.png` or `.jpg`. Aim for less than 200 KB each: `cwebp -q 82 new-tab-dark.png -o new-tab-dark.webp`.
- **Language:** to show a different picture in each language, add it before the extension: `new-tab-dark.pt-BR.webp`, `new-tab-dark.fr.webp`. The name without a language is used for all the others.
- With only one of the two themes, that picture is used in both.

## Where to change things

| What | Where |
|---|---|
| Names on `/supporters` | `src/supporters.ts`: one line for each person, only who asked to be listed |
| News | `news.entries` in each `home.json`, the newest first |
| Questions and answers | `faq.items` in each `home.json` |
| Texts and measured numbers | `src/locales/<language>/`: `site.json` (every page), `home.json`, `privacy.json` and `supporters.json`. The keys are the same in all languages, or the build stops |
| Bars of the Memory Saver chart | `MEASURED` in `src/sections/Performance.tsx`. They come from the first table of the README of the browser |
| VirusTotal text of the downloads | `verify.scans` in each `home.json`, and `SCANNED` in `src/sections/Downloads.tsx`: it shows only for the release it is about |
| Release shown until GitHub answers, or when it doesn't | `src/releases.json`, written by `npm run releases` |
| Date of the privacy policy | `EFFECTIVE` in `src/pages/Privacy.tsx` and `privacy.effective` in each `privacy.json` |
| Icons and the picture for shared links | `favicon.svg` (the detailed logo of the program, also every logo on the pages; never a simplified drawing), `favicon.ico`, `apple-touch-icon.png` (180 × 180), `og.png` (1200 × 630) and one `og-<language>.png` for each other language, drawn by `node scripts/og.mjs` after a build, in `public/` |

## Languages

An address with a language in it always opens in that language. The addresses in English are also the ones people type, so there `src/boot.js` takes a first visit to the visitor's language, before the page is drawn and without asking any server:

1. A browser in Portuguese, French, Russian, Turkish or Hindi gets that language.
2. A browser in English gets the language of the region, read from the computer's time zone (`src/regions.ts`): Brazil, France, Russia or Turkey. India has no region of its own, because many people there read English or another language.
3. A browser in another language gets the language of the region only when it is also in the browser's list.
4. Everything else stays in English.

What the visitor picks at the top of the page wins from then on. Links between the languages are plain links, so search engines find all of them.

To add a language, copy the folder `src/locales/en`, translate it, and add a line to `src/lib/locales.ts`, `src/lib/i18n.tsx`, `src/lib/format.ts` and `src/regions.ts`. The fonts have the letters of Western European languages, Russian and Turkish. Hindi uses the Devanagari font of the visitor's system; another alphabet needs its own files in `src/styles/fonts.css`.

## Releases and downloads

The page shows the releases of `src/releases.json` at once and asks GitHub for the two latest ones. The answer is kept in the browser for three hours. When there is no answer, the page says so and links to the releases on GitHub.

- With a stable release and a newer beta, visitors choose between the two. The big button always offers the stable one.
- A system that has no files in the latest release keeps those of the release before it, and the page says which one that is.
- The big button follows the system and the processor. Safari and Firefox don't tell the processor of a Mac, so there it offers both files.

## Publish

The site is hosted on Netlify, which reads `netlify.toml` (how to build) and `public/_headers` (cache and security headers).

- **By hand:** `npm run build`, then `npx netlify-cli deploy --prod --dir dist`. This needs a Netlify account with access to the project.
- **On every push:** in the Netlify project, connect the GitHub repository and set the base directory to `website`. Pushes that don't touch this folder don't build the site.

The domain is registered at GoDaddy and uses Netlify's name servers (Netlify DNS), so its records are changed in Netlify, not at GoDaddy. Netlify also renews the HTTPS certificate.

After each release of the browser, run `npm run releases`, look at the change in `src/releases.json` and publish the site again. Visitors see the new version before that too, because the page asks GitHub.

Leave Netlify's analytics off: the privacy policy says that the site has none. `public/CNAME` is only for GitHub Pages; Netlify ignores it.
