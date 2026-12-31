import { useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";
import { type FileKey, useReleases } from "../lib/releases";
import type { Platform } from "../lib/system";
import { Icon } from "./Icon";

interface Button {
  platform: Platform;
  /** The processors that see it (data-for-arch). */
  arch: string;
  file: FileKey;
  label: "windows" | "linux" | "linuxArm" | "macosArm" | "macosIntel";
  quiet?: boolean;
}

/** A Mac that doesn't tell its processor gets both files. Windows for ARM runs the x64 one. */
const BUTTONS: Button[] = [
  { platform: "windows", arch: "x64 arm unknown", file: "winSetup", label: "windows" },
  { platform: "linux", arch: "x64 unknown", file: "deb", label: "linux" },
  { platform: "linux", arch: "arm", file: "armDeb", label: "linuxArm" },
  { platform: "macos", arch: "arm unknown", file: "macArmDmg", label: "macosArm" },
  { platform: "macos", arch: "x64", file: "macIntelDmg", label: "macosIntel" },
  { platform: "macos", arch: "unknown", file: "macIntelDmg", label: "macosIntel", quiet: true },
];

/**
 * The installer for the visitor's system. All of them are in the page and the
 * styles show the right one (data-for-os and data-for-arch), so it is there
 * from the first paint. Without a file for that system it leads to the list.
 */
export function DownloadButton() {
  const { t, locale } = useI18n();
  const { main } = useReleases();
  const list = `${addressOf("home", locale)}#downloads`;
  return (
    <>
      {BUTTONS.map(({ platform, arch, file, label, quiet }) => (
        <a
          key={`${label}-${arch}`}
          data-for-os={platform}
          data-for-arch={arch}
          href={main[platform].files[file]?.url ?? list}
          className={`btn ${quiet ? "btn-quiet" : "btn-primary"}`}
        >
          <Icon name="download" />
          {t.download[label]}
        </a>
      ))}
      <a data-for-os="other" href={list} className="btn btn-primary">
        {t.download.other}
      </a>
    </>
  );
}
