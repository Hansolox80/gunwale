import { createContext, createElement, type ReactNode, useContext, useEffect, useState } from "react";
import snapshot from "../releases.json";
import type { Platform } from "./system";

export const REPOSITORY = "https://github.com/Hansolox80/gunwale";
export const PATREON = "https://patreon.com/gunwale";
export const STORE = "https://apps.microsoft.com/detail/9ncj4p9cd14q";
/** The snapshot has everything up to the last build of the site, so the two newest releases are enough. */
const API = "https://api.github.com/repos/Hansolox80/gunwale/releases?per_page=2";
const DOWNLOADS = `${REPOSITORY}/releases/download/`;

export type FileKey =
  | "winSetup"
  | "winPortable"
  | "winExe"
  | "deb"
  | "appImage"
  | "linuxTar"
  | "linuxExe"
  | "armDeb"
  | "armAppImage"
  | "armTar"
  | "macArmDmg"
  | "macArmZip"
  | "macIntelDmg"
  | "macIntelZip"
  | "sums";

export interface ReleaseFile {
  name: string;
  url: string;
  /** Bytes. */
  size: number;
}

/** What the site keeps of each release: src/releases.json has the same form (scripts/releases.mjs). */
interface Saved {
  tag: string;
  /** "Gunwale 1.0-b7 — Keel (Open Sea)" */
  title: string;
  prerelease: boolean;
  /** Name and bytes. */
  files: [name: string, size: number][];
}

export interface Release {
  tag: string;
  codename: string;
  url: string;
  prerelease: boolean;
  files: Partial<Record<FileKey, ReleaseFile>>;
}

/** The newest release of a channel, and for each system the newest one that has its files: macOS comes out later. */
export type Channel = { current: Release } & Record<Platform, Release>;

export type ChannelId = "stable" | "beta";

export interface Releases {
  /** A stable release first. A beta only while it is newer than the stable one, or while there is none. */
  channels: Partial<Record<ChannelId, Channel>>;
  /** What the page offers before anyone chooses. */
  main: Channel;
  /** GitHub didn't answer: there may be something newer. */
  unchecked: boolean;
}

const PATTERNS: [FileKey, RegExp][] = [
  ["winSetup", /windows-x64-setup\.exe$/i],
  ["winPortable", /windows-x64-portable\.zip$/i],
  ["winExe", /windows-x64\.exe$/i],
  ["deb", /amd64\.deb$/i],
  ["appImage", /x86_64\.appimage$/i],
  ["linuxTar", /linux-x86_64\.tar\.gz$/i],
  ["linuxExe", /linux-x86_64$/i],
  ["armDeb", /arm64\.deb$/i],
  ["armAppImage", /aarch64\.appimage$/i],
  ["armTar", /linux-aarch64\.tar\.gz$/i],
  ["macArmDmg", /macos-arm64\.dmg$/i],
  ["macArmZip", /macos-arm64\.zip$/i],
  ["macIntelDmg", /macos-x86_64\.dmg$/i],
  ["macIntelZip", /macos-x86_64\.zip$/i],
  ["sums", /^sha256sums\.txt$/i],
];

/** Without it, a release has nothing for that system yet. */
const MAIN_FILE: Record<Platform, FileKey> = { windows: "winSetup", linux: "deb", macos: "macArmDmg" };

/** "v1.0.0-beta.7" -> "1.0.0-beta.7" */
export function versionOf(release: { tag: string }): string {
  return release.tag.replace(/^v/, "");
}

/** "v1.0.0-beta.7.1" -> "1.0-b7.1", the short name that the browser itself shows (src/branding.rs). */
export function displayVersion(release: Release): string {
  return versionOf(release)
    .replace(/^(\d+\.\d+)\.0(?=-|$)/, "$1")
    .replace(/-(beta|rc)\.(\d+(?:\.\d+)*)$/, (_, stage: string, number: string) => `-${stage === "beta" ? "b" : stage}${number}`);
}

/** Order of versions as in SemVer: 1.0.0-beta.7 < 1.0.0-beta.7.1 < 1.0.0-rc.1 < 1.0.0 < 1.0.1-beta.1. Above 0, `a` is newer. */
export function compareVersions(a: { tag: string }, b: { tag: string }): number {
  const parts = (release: { tag: string }) => {
    const [core = "", ...stage] = versionOf(release).split("+")[0]!.split("-");
    return { core: core.split("."), stage: stage.length ? stage.join("-").split(".") : null };
  };
  const list = (left: string[], right: string[]): number => {
    for (let i = 0; i < Math.max(left.length, right.length); i++) {
      const [x, y] = [left[i], right[i]];
      if (x === y) continue;
      if (x === undefined || y === undefined) return x === undefined ? -1 : 1;
      const [m, n] = [Number(x), Number(y)];
      // A number comes before a word.
      if (Number.isNaN(m) || Number.isNaN(n)) return Number.isNaN(m) === Number.isNaN(n) ? (x < y ? -1 : 1) : Number.isNaN(m) ? 1 : -1;
      return m - n;
    }
    return 0;
  };
  const [left, right] = [parts(a), parts(b)];
  return (
    list(left.core, right.core) ||
    (left.stage && right.stage ? list(left.stage, right.stage) : Number(!left.stage) - Number(!right.stage))
  );
}

function releaseOf({ tag, title, prerelease, files }: Saved): Release {
  const found: Release["files"] = {};
  for (const [key, pattern] of PATTERNS) {
    const file = files.find(([name]) => pattern.test(name));
    if (file) found[key] = { name: file[0], size: file[1], url: `${DOWNLOADS}${encodeURIComponent(tag)}/${encodeURIComponent(file[0])}` };
  }
  return {
    tag,
    // "Gunwale 1.0-b7 — Keel (Open Sea)" -> "Keel (Open Sea)"
    codename: title.split(/\s[—–-]\s/)[1]?.trim() ?? "",
    url: `${REPOSITORY}/releases/tag/${encodeURIComponent(tag)}`,
    prerelease,
    files: found,
  };
}

/** What the page offers, from the releases of the last build and the ones that GitHub just told (`fresh`). */
export function group(built: Saved[], fresh: Saved[] = [], unchecked = false): Releases {
  const known = [...fresh].sort(compareVersions).at(-1);
  // GitHub's answer has the newest one: a release of the build above it was taken down.
  const kept = built.filter((old) => !known || (compareVersions(old, known) <= 0 && !fresh.some(({ tag }) => tag === old.tag)));
  const all = [...fresh, ...kept].sort(compareVersions).reverse().map(releaseOf);
  const stable = all.filter(({ prerelease }) => !prerelease);
  const beta = all.filter(({ prerelease }) => prerelease);

  // `rest` is where a system finds its files when the channel has none for it yet.
  const channel = ([current]: Release[], rest: Release[]): Channel | undefined => {
    if (!current) return undefined;
    const newest = (platform: Platform) => rest.find(({ files }) => files[MAIN_FILE[platform]]) ?? current;
    return { current, windows: newest("windows"), linux: newest("linux"), macos: newest("macos") };
  };
  const channels: Releases["channels"] = {};
  const harbor = channel(stable, [...stable, ...beta]);
  if (harbor) channels.stable = harbor;
  const openSea = channel(beta, all);
  if (openSea && (!harbor || compareVersions(openSea.current, harbor.current) > 0)) channels.beta = openSea;
  const main = channels.stable ?? channels.beta;
  if (!main) throw new Error("src/releases.json has no releases");
  return { channels, main, unchecked };
}

const text = (value: unknown): string => (typeof value === "string" ? value : "");

/** The part of GitHub's answer that the site keeps. Null when it isn't a list of releases. */
export function readAnswer(answer: unknown): Saved[] | null {
  if (!Array.isArray(answer)) return null;
  return (answer as Record<string, unknown>[])
    .filter((item) => /^v?\d+\.\d+\.\d+/.test(text(item?.tag_name)) && item.draft !== true)
    .map((item) => ({
      tag: text(item.tag_name),
      title: text(item.name),
      prerelease: item.prerelease === true,
      files: (Array.isArray(item.assets) ? (item.assets as Record<string, unknown>[]) : []).map(({ name, size }) => [
        text(name),
        Number(size) || 0,
      ]),
    }));
}

const BUILT = snapshot as Saved[];
const FROM_BUILD = group(BUILT);

/** The release that the built pages show, for the data of search engines. */
export const NEWEST = FROM_BUILD.main;

const CACHE_KEY = "releases";
const FRESH_FOR = 3 * 60 * 60 * 1000;

interface Cache {
  at: number;
  list: Saved[];
}

/** Another version of the site, or someone else, may have written something different there. */
function readCache(): Cache | null {
  try {
    const cache = JSON.parse(localStorage.getItem(CACHE_KEY) ?? "null") as Partial<Cache> | null;
    const valid =
      typeof cache?.at === "number" &&
      Array.isArray(cache.list) &&
      cache.list.every((item) => typeof item?.tag === "string" && typeof item.title === "string" && Array.isArray(item.files));
    return valid ? (cache as Cache) : null;
  } catch {
    return null;
  }
}

async function askGitHub(signal: AbortSignal): Promise<Saved[] | null> {
  const response = await fetch(API, { signal, headers: { Accept: "application/vnd.github+json" } });
  return response.ok ? readAnswer(await response.json()) : null;
}

const Context = createContext(FROM_BUILD);

/** The releases of the build at once, then what GitHub says. Its answer is good for three hours. */
export function ReleasesProvider({ children }: { children: ReactNode }) {
  const [releases, setReleases] = useState(FROM_BUILD);

  useEffect(() => {
    const cache = readCache();
    const age = cache ? Date.now() - cache.at : Infinity;
    const isFresh = age >= 0 && age < FRESH_FOR;
    if (cache) setReleases(group(BUILT, cache.list));
    if (isFresh) return;

    const abort = new AbortController();
    askGitHub(abort.signal)
      .catch(() => null)
      .then((list) => {
        if (abort.signal.aborted) return;
        // Offline, over GitHub's limit of requests, or an answer that says nothing: what is on the page stays.
        if (!list?.length) {
          setReleases((shown) => ({ ...shown, unchecked: true }));
          return;
        }
        setReleases(group(BUILT, list));
        try {
          localStorage.setItem(CACHE_KEY, JSON.stringify({ at: Date.now(), list } satisfies Cache));
        } catch {
          // Without storage the next page asks again.
        }
      });
    return () => abort.abort();
  }, []);

  return createElement(Context, { value: releases }, children);
}

export function useReleases(): Releases {
  return useContext(Context);
}
