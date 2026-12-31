/*
  `npm run releases`: writes src/releases.json, the releases that the built pages
  show until GitHub answers in the visitor's browser. Run it after each release
  of the browser, look at the change and publish the site again.
*/
import { writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const API = "https://api.github.com/repos/Hansolox80/gunwale/releases?per_page=30";
const FILE = join(resolve(import.meta.dirname, ".."), "src/releases.json");
/** One file of each system: a release without it leaves that system with an older one. */
const SYSTEMS = { Windows: /windows-x64-setup\.exe$/i, Linux: /amd64\.deb$/i, macOS: /macos-arm64\.dmg$/i };

const response = await fetch(API, { headers: { Accept: "application/vnd.github+json" } });
if (!response.ok) throw new Error(`GitHub answered ${response.status}. Over its limit of requests? Try again in a while.`);
const releases = (await response.json()).filter(({ draft }) => !draft);

// The newest stable one and the newest beta, and for each system the newest one that has its files.
const has = (pattern) => (release) => release.assets.some(({ name }) => pattern.test(name));
const kept = new Set([false, true].map((beta) => releases.find(({ prerelease }) => prerelease === beta)).filter(Boolean));
for (const [system, pattern] of Object.entries(SYSTEMS)) {
  const newest = releases.find(has(pattern));
  if (!newest) throw new Error(`No release has files for ${system}`);
  kept.add(newest);
}

const lines = releases
  .filter((release) => kept.has(release))
  .map(({ tag_name, name, prerelease, assets }) => {
    const files = assets.map((asset) => `      ${JSON.stringify([asset.name, asset.size]).replace(",", ", ")}`);
    return `  {
    "tag": ${JSON.stringify(tag_name)},
    "title": ${JSON.stringify(name)},
    "prerelease": ${prerelease},
    "files": [
${files.join(",\n")}
    ]
  }`;
  });
writeFileSync(FILE, `[\n${lines.join(",\n")}\n]\n`);
console.log(`src/releases.json: ${[...kept].map(({ tag_name }) => tag_name).join(", ")}`);
