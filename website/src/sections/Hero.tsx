import type { ReactNode } from "react";
import { DownloadButton } from "../components/DownloadButton";
import { GitHubIcon } from "../components/Icon";
import { fileSize } from "../lib/format";
import { fill, rich, useI18n } from "../lib/i18n";
import { type FileKey, REPOSITORY, useReleases, versionOf } from "../lib/releases";
import type { Platform } from "../lib/system";
import { Proof } from "./Proof";
import { Showcase } from "./Showcase";

export function Hero() {
  const { t } = useI18n();
  const { channels } = useReleases();
  return (
    <section aria-labelledby="title" className="pt-8 sm:pt-11">
      <div className="wrap">
        {/* The newest version, or the stable one and the beta that is ahead of it. */}
        <p className="flex flex-wrap gap-2">
          {[channels.stable, channels.beta].map(
            (channel) =>
              channel && (
                <a
                  key={channel.current.tag}
                  href={channel.current.url}
                  title={t.hero.releaseNotes}
                  className="relative inline-flex min-h-8 items-center rounded-full after:absolute after:inset-x-0 after:-inset-y-1.5 border border-line-strong px-3.5 text-xs text-soft transition-colors hover:border-faint hover:text-ink"
                >
                  <span>
                    <span className="font-mono text-ink">{channel.current.tag}</span>
                    {channel.current.codename && ` — ${channel.current.codename}`}
                  </span>
                </a>
              ),
          )}
        </p>
        <h1 id="title" className="mt-5 text-h1">
          {t.hero.titleTop} <br />
          {t.hero.titleBottom}
        </h1>
        <div className="mt-5 grid items-start gap-x-12 gap-y-6 sm:mt-6 min-[76rem]:grid-cols-[minmax(0,1fr)_auto]">
          <p className="max-w-[41rem] text-lead text-soft">{t.hero.subtitle}</p>
          <div className="min-[76rem]:max-w-[31.5rem]">
            <div className="grid gap-2.5 xs:flex xs:flex-wrap">
              <DownloadButton />
              <a href="#downloads" data-for-os="windows linux macos" className="btn btn-quiet">
                {t.hero.all}
              </a>
              <a href={REPOSITORY} data-for-os="other" className="btn btn-quiet">
                <GitHubIcon />
                {t.hero.github}
              </a>
            </div>
            <Details />
          </div>
        </div>
      </div>
      <div className="scene mt-8 sm:mt-9">
        <Showcase />
        <Proof />
      </div>
    </section>
  );
}

/** A small link whose touch area is as tall as a finger, without moving the text around it. */
const SMALL_LINK = "link relative pointer-coarse:after:absolute pointer-coarse:after:-inset-x-2 pointer-coarse:after:-inset-y-3";

/** The line under the button: version, format, size and what it needs, for the visitor's system. */
function Details() {
  const { t, locale } = useI18n();
  const { main } = useReleases();
  const text = t.hero.details;

  /** The first line of a system. `file` is the one whose size it tells. */
  const version = (platform: Platform, file?: FileKey, words = text[platform], other: FileKey = "appImage") => {
    const release = main[platform];
    const size = file && release.files[file]?.size;
    return rich(
      fill(words, {
        version: versionOf(release),
        size: size ? fill(t.hero.sizeOf, { size: fileSize(size, locale) }) : "",
      }),
      {
        version: (words) => <span className="font-mono text-ink">{words}</span>,
        alternative: (words) => (
          <a className={SMALL_LINK} href={release.files[other]?.url ?? "#downloads"}>
            {words}
          </a>
        ),
      },
    );
  };
  const line = (platform: Platform, arch: string, content: ReactNode) => (
    <p data-for-os={platform} data-for-arch={arch} className="mt-3 text-xs text-soft">
      {content}
    </p>
  );

  return (
    <>
      {line("windows", "x64 arm unknown", version("windows", "winSetup"))}
      {line("windows", "arm", text.windowsArm)}
      {line("linux", "x64 unknown", version("linux", "deb"))}
      {line("linux", "arm", version("linux", "armDeb", text.linuxArm, "armAppImage"))}
      {line("macos", "arm", version("macos", "macArmDmg"))}
      {line("macos", "x64", version("macos", "macIntelDmg"))}
      {line("macos", "unknown", version("macos"))}
      {line("macos", "unknown", text.macWhich)}
      <p data-for-os="other" className="mt-3 text-xs text-soft">
        {text.other}
      </p>
      <p data-for-os="windows linux macos" className="text-xs">
        <a href={REPOSITORY} className="link inline-flex min-h-6 items-center pointer-coarse:min-h-11">
          {t.hero.github}
        </a>
      </p>
    </>
  );
}
