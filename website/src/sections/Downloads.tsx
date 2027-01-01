import { type ReactNode, useId, useState } from "react";
import { CopyCommand } from "../components/CopyCommand";
import { Icon } from "../components/Icon";
import { Tabs } from "../components/Tabs";
import { fileSize } from "../lib/format";
import { fill, rich, useI18n } from "../lib/i18n";
import {
  type ChannelId,
  displayVersion,
  type FileKey,
  PATREON,
  REPOSITORY,
  type Release,
  type ReleaseFile,
  STORE,
  useReleases,
  versionOf,
} from "../lib/releases";
import { type Platform, useArch, useSystem } from "../lib/system";

const FILES = {
  windows: ["winSetup", "winPortable", "winExe"],
  linux: ["deb", "appImage", "linuxTar", "linuxExe", "armDeb", "armAppImage", "armTar"],
  macos: ["macArmDmg", "macArmZip", "macIntelDmg", "macIntelZip"],
} as const satisfies Record<Platform, FileKey[]>;

type ListedFile = (typeof FILES)[Platform][number];

const NAMES: { id: Platform; text: string }[] = [
  { id: "windows", text: "Windows" },
  { id: "linux", text: "Linux" },
  { id: "macos", text: "macOS" },
];

const panelOf = (platform: Platform) => `platform-panel-${platform}`;

const Version = (words: string) => <span className="font-mono text-[0.95em] text-ink">{words}</span>;
const Strong = (words: string) => <strong className="text-ink">{words}</strong>;
const linkTo = (href: string) => (words: string) => (
  <a className="link" href={href}>
    {words}
  </a>
);

export function Downloads() {
  const { downloads: text, nav } = useI18n().t;
  const support = nav.support;
  const { channels, main, unchecked } = useReleases();
  const system = useSystem();
  const [picked, setPicked] = useState<Platform>();
  const [channelId, setChannelId] = useState<ChannelId>("stable");
  const platform = picked ?? (system === null || system === "other" ? "windows" : system);
  const channel = channels[channelId] ?? main;

  return (
    <section id="downloads" aria-labelledby="downloads-title" className="section border-t border-line">
      <div className="wrap">
        <h2 id="downloads-title" className="text-h2">
          {text.title}
        </h2>
        {channels.stable && channels.beta && (
          <fieldset className="mt-6 grid max-w-[36rem] gap-2 xs:grid-cols-2">
            <legend className="sr-only">{text.channel}</legend>
            {(["stable", "beta"] as const).map((id) => (
              <label key={id} className="channel">
                <input
                  type="radio"
                  name="channel"
                  className="sr-only"
                  checked={channels[id] === channel}
                  onChange={() => setChannelId(id)}
                />
                <span className="font-medium">{text.channels[id]}</span>
                <span className="font-mono text-xs text-soft">{channels[id]?.current.tag}</span>
              </label>
            ))}
          </fieldset>
        )}
        <p className="mt-4 max-w-[42rem] text-lead text-soft">
          {rich(fill(text.intro, { version: versionOf(channel.current) }), { version: Version })}{" "}
          {channel.current.prerelease && rich(text.beta, { issues: linkTo(`${REPOSITORY}/issues`) })}
        </p>
        <p className="mt-2 max-w-[42rem] text-sm text-soft">
          {text.count}{" "}
          <a className="link inline-flex items-center gap-1.5 whitespace-nowrap pointer-coarse:min-h-11" href={PATREON}>
            <Icon name="heart" className="size-3.5" />
            {support}
          </a>
        </p>
        {unchecked && (
          <p className="mt-3 text-sm text-soft">{rich(text.unchecked, { releases: linkTo(`${REPOSITORY}/releases`) })}</p>
        )}

        <Tabs
          label={text.platforms}
          name="platform"
          tabs={NAMES}
          panelOf={panelOf}
          value={platform}
          onChange={setPicked}
          className="mt-8 border-b border-line lg:mt-10"
        />
        {NAMES.map(({ id, text: name }) => (
          // The built page has the three lists: the styles choose one by the visitor's system until React is
          // here (data-panel). Without scripts they stay one below the other.
          <div
            key={id}
            role="tabpanel"
            id={panelOf(id)}
            aria-labelledby={`platform-tab-${id}`}
            data-panel={system === null ? id : undefined}
            hidden={system !== null && id !== platform}
            className="pt-5"
          >
            <h3 className="panel-name mb-2 text-h3">{name}</h3>
            <Files platform={id} release={channel[id]} newest={channel.current} />
          </div>
        ))}
        <p className="mt-6 max-w-[46rem] text-sm text-soft">{rich(text.updates, { strong: Strong })}</p>
        <Trust release={channel[platform]} />
      </div>
    </section>
  );
}

/** Everything about the files of one system, all from the same release. */
function Files({ platform, release, newest }: { platform: Platform; release: Release; newest: Release }) {
  const { downloads: text } = useI18n().t;
  const recommended = useRecommended(platform);
  return (
    <>
      <p className="text-sm text-soft">{text.requirement[platform]}</p>
      {platform === "macos" && (
        <p className="mt-4 flex gap-3 rounded-lg border border-line bg-surface px-4 py-3.5 text-sm text-soft sm:px-5">
          <Icon name="warning" className="mt-0.75 size-4 flex-none text-notice" />
          <span>
            <strong className="text-ink">{text.macNotice.title}.</strong> {text.macNotice.text}
          </span>
        </p>
      )}
      {release.tag !== newest.tag && (
        <p className="mt-3 text-sm text-soft">
          {rich(fill(text.olderVersion, { version: versionOf(release) }), { version: Version })}
        </p>
      )}
      <ul className="mt-4 divide-y divide-line rounded-lg border border-line bg-surface">
        {FILES[platform].map((key) => {
          const file = release.files[key];
          return file && <FileRow key={key} fileKey={key} file={file} main={key === recommended} />;
        })}
        {platform === "windows" && (
          <li className="grid gap-x-6 gap-y-3 px-4 py-4 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-center sm:px-5">
            <div>
              <h4 className="font-sans text-base font-semibold">{text.store.name}</h4>
              <p className="text-sm text-soft">{text.store.text}</p>
            </div>
            <a href={STORE} aria-label={`${text.store.get}: ${text.store.name}`} className="btn btn-quiet sm:min-w-32">
              {text.store.get}
            </a>
          </li>
        )}
      </ul>
      {platform === "linux" && <p className="mt-4 text-sm text-soft">{rich(text.linuxTip, { needs: linkTo(`${REPOSITORY}#what-linux-needs`) })}</p>}
      <Verify platform={platform} release={release} recommended={recommended} />
    </>
  );
}

/** Nothing on a Mac that doesn't tell its processor, and on other systems looking at the files for Macs. */
function useRecommended(platform: Platform): ListedFile | undefined {
  const system = useSystem();
  const arch = useArch();
  if (platform === "windows") return "winSetup";
  if (platform === "linux") return system === "linux" && arch === "arm" ? "armDeb" : "deb";
  if (system !== "macos" || arch === "unknown") return undefined;
  return arch === "arm" ? "macArmDmg" : "macIntelDmg";
}

function FileRow({ fileKey, file, main }: { fileKey: ListedFile; file: ReleaseFile; main: boolean }) {
  const { t, locale } = useI18n();
  const { downloads: text } = t;
  const { name, text: note } = text.files[fileKey];
  return (
    <li className="grid items-center gap-x-6 gap-y-3 px-4 py-4 sm:grid-cols-[minmax(0,1fr)_auto] sm:px-5 lg:grid-cols-[minmax(0,5fr)_minmax(0,6fr)_auto]">
      <div>
        <h4 className="flex flex-wrap items-baseline gap-x-2.5 font-sans text-base font-semibold">
          {name}
          {main && (
            <span className="rounded-full border border-accent px-2 text-xs font-medium text-link">{text.recommended}</span>
          )}
        </h4>
        <p className="text-sm text-soft">{note}</p>
      </div>
      <p className="flex flex-wrap gap-x-4 font-mono text-xs text-faint max-lg:sm:col-start-1 lg:justify-end">
        <span className="wrap-anywhere">{file.name}</span>
        {file.size > 0 && <span className="whitespace-nowrap text-soft">{fileSize(file.size, locale)}</span>}
      </p>
      <a
        href={file.url}
        aria-label={`${text.download}: ${name}, ${file.name}`}
        className={`btn ${main ? "btn-primary" : "btn-quiet"} sm:row-start-1 sm:min-w-32 max-lg:sm:col-start-2 max-lg:sm:row-span-2 lg:col-start-3`}
      >
        {text.download}
      </a>
    </li>
  );
}

/** Reads the checksums in the way of each system. On Windows it is one file at a time. */
const CHECKSUM: Record<Platform, (name: string) => string> = {
  windows: (name) => `Get-FileHash .\\${name} -Algorithm SHA256`,
  linux: () => "sha256sum -c SHA256SUMS.txt --ignore-missing",
  macos: () => "shasum -a 256 -c SHA256SUMS.txt --ignore-missing",
};

interface VerifyProps {
  platform: Platform;
  release: Release;
  recommended?: ListedFile;
}

/** How to check a file of this system. The commands are always for the file chosen here, of the release listed above. */
function Verify({ platform, release, recommended }: VerifyProps) {
  const { verify } = useI18n().t.downloads;
  const select = useId();
  const [picked, setPicked] = useState<ListedFile>();
  const listed = FILES[platform].filter((key) => release.files[key]);
  const key = listed.find((id) => id === picked) ?? listed.find((id) => id === recommended) ?? listed[0];
  const file = key && release.files[key];
  if (!file) return null;

  return (
    <details className="group mt-6 rounded-lg border border-line">
      <summary className="flex min-h-14 items-center justify-between gap-4 rounded-lg px-4 py-2 font-medium transition-colors hover:bg-hover sm:px-5">
        {verify.title}
        <Icon name="down" className="size-4 flex-none text-soft transition-transform group-open:rotate-180" />
      </summary>
      <div className="space-y-6 border-t border-line px-4 py-5 text-sm text-soft sm:px-5">
        {platform !== "linux" && (
          <div className="max-w-[46rem] space-y-3">
            <p>{verify[platform]}</p>
            {platform === "macos" && <CopyCommand command="xattr -cr /Applications/Gunwale.app" />}
          </div>
        )}
        <div data-when="live" className="max-w-[46rem]">
          <label htmlFor={select} className="block font-medium text-ink">
            {verify.file}
          </label>
          <span className="relative mt-1.5 block">
            <select id={select} value={key} onChange={(event) => setPicked(event.target.value as ListedFile)} className="select">
              {listed.map((id) => (
                <option key={id} value={id} className="bg-surface text-ink">
                  {release.files[id]?.name}
                </option>
              ))}
            </select>
            <Icon name="down" className="pointer-events-none absolute inset-y-0 right-3 my-auto size-4" />
          </span>
        </div>
        <div className="grid gap-x-12 gap-y-7 lg:grid-cols-2 [&>*]:min-w-0">
          <Check title={verify.whole.title} text={rich(verify.whole.text, { sums: linkTo(sumsOf(release)) })}>
            <CopyCommand label={platform === "windows" ? "PowerShell" : undefined} command={CHECKSUM[platform](file.name)} />
            {platform === "windows" && <p className="text-xs">{verify.whole.powershell}</p>}
          </Check>
          <Check
            title={verify.origin.title}
            text={rich(verify.origin.text, {
              attestation: linkTo("https://docs.github.com/actions/concepts/security/artifact-attestations"),
              cli: linkTo("https://cli.github.com"),
            })}
          >
            <CopyCommand command={`gh attestation verify ${file.name} --repo Hansolox80/gunwale`} />
          </Check>
          {release.tag === SCANNED && (
            <Check title={verify.scans.title} text={rich(verify.scans.text, { scans: linkTo(`${REPOSITORY}#security-scans`) })} />
          )}
        </div>
      </div>
    </details>
  );
}

/** The release that the text about VirusTotal (verify.scans) and the table in the README are about. */
const SCANNED = "v1.0.0-beta.9";

const sumsOf = (release: Release) => release.files.sums?.url ?? release.url;

/** Where the files come from, why a system warns about them and how to check one. Visible without opening anything. */
function Trust({ release }: { release: Release }) {
  const { trust } = useI18n().t.downloads;
  const scanned = release.tag === SCANNED;
  const scans = linkTo(`${REPOSITORY}#security-scans`);
  const facts = scanned ? [...trust.facts, fill(trust.scanned, { version: versionOf(release) })] : trust.facts;
  return (
    <div id="check" className="mt-12 border-t border-line pt-8">
      <h3 className="text-h3">{trust.title}</h3>
      <ul className="mt-4 grid gap-x-10 gap-y-2 sm:grid-cols-2">
        {facts.map((fact) => (
          <li key={fact} className="flex gap-3 text-sm text-soft">
            <Icon name="check" className="mt-0.75 size-4 flex-none text-link" />
            {fact}
          </li>
        ))}
      </ul>
      <div className="mt-8 grid gap-x-12 gap-y-8 lg:grid-cols-2">
        <div>
          <h4 className="font-sans text-base font-semibold">{trust.whyTitle}</h4>
          <p className="mt-2 text-sm text-soft">{rich(trust.why, { store: linkTo(STORE) })}</p>
        </div>
        <div>
          <h4 className="font-sans text-base font-semibold">{trust.checkTitle}</h4>
          <ol className="mt-2 list-decimal space-y-1.5 pl-5 text-sm text-soft marker:font-mono marker:text-faint">
            <li>{rich(trust.compare, { sums: linkTo(sumsOf(release)) })}</li>
            {scanned && <li>{rich(trust.report, { scans })}</li>}
            <li>{rich(trust.stop, { issues: linkTo(`${REPOSITORY}/issues`) })}</li>
          </ol>
          <p className="mt-3 text-sm text-soft">{trust.decide}</p>
          {!scanned && (
            <p className="mt-2 text-sm text-soft">
              {rich(fill(trust.notScanned, { version: displayVersion(release) }), { scans })}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

function Check({ title, text, children }: { title: string; text: ReactNode; children?: ReactNode }) {
  return (
    <div className="space-y-3">
      <h4 className="font-sans text-sm font-semibold text-ink">{title}</h4>
      <p className="-mt-2">{text}</p>
      {children}
    </div>
  );
}
