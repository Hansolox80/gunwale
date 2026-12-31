import type { ReactNode } from "react";
import { rich, useI18n } from "../lib/i18n";
import { PATREON, REPOSITORY } from "../lib/releases";

/** When the policy last changed. The text of the date is in the language files (privacy.effective). */
const EFFECTIVE = "2026-12-31";

const link = (href: string) => (words: string) => (
  <a className="link wrap-anywhere" href={href}>
    {words}
  </a>
);

const MARKS = {
  issues: link(`${REPOSITORY}/issues`),
  microsoft: link("https://privacy.microsoft.com/privacystatement"),
  patreon: link(PATREON),
  webview: link("https://learn.microsoft.com/microsoft-edge/webview2/concepts/data-privacy"),
  strong: (words: string) => <strong className="text-ink">{words}</strong>,
};

export function Privacy() {
  const { privacy } = useI18n().t;
  const { commitment, device, extensions, network, files, support, website, contact } = privacy;
  const contents = [
    ["commitment", commitment.title],
    ["device", device.title],
    ["extensions", extensions.title],
    ["network", network.title],
    ["files", files.title],
    ["support", support.title],
    ["website", website.title],
    ["contact", contact.title],
  ] as const;

  return (
    <article className="wrap grid grid-cols-[minmax(0,1fr)] gap-x-16 pt-10 pb-20 sm:pt-14 lg:grid-cols-[minmax(0,48rem)_minmax(0,1fr)] lg:pb-28">
      <header>
        <h1 className="text-h2">{privacy.title}</h1>
        <p className="mt-3 text-sm text-soft">
          {rich(privacy.effective, { date: (words) => <time dateTime={EFFECTIVE}>{words}</time> })}
        </p>
        <p className="mt-6 text-lead">{privacy.summary}</p>
      </header>

      <nav
        aria-labelledby="contents"
        className="mt-8 border-y border-line py-4 lg:sticky lg:top-24 lg:col-start-2 lg:row-span-2 lg:row-start-1 lg:mt-2 lg:self-start lg:border-y-0 lg:border-l lg:py-0 lg:pl-6"
      >
        <h2 id="contents" className="font-sans text-sm tracking-normal">
          {privacy.contents}
        </h2>
        <ul className="mt-1 text-sm text-soft">
          {contents.map(([id, title]) => (
            <li key={id}>
              <a href={`#${id}`} className="flex min-h-9 items-center transition-colors hover:text-ink pointer-coarse:min-h-11">
                {title}
              </a>
            </li>
          ))}
        </ul>
      </nav>

      <div className="text-soft">
        <Part id="commitment" title={commitment.title}>
          <Paragraphs texts={commitment.text} />
        </Part>
        <Part id="device" title={device.title}>
          <p>{device.intro}</p>
          <ul className="list-disc space-y-1.5 pl-5 marker:text-faint">
            {device.items.map((item) => (
              <li key={item}>{rich(item, MARKS)}</li>
            ))}
          </ul>
          <Paragraphs texts={device.text} />
        </Part>
        <Part id="extensions" title={extensions.title}>
          <Paragraphs texts={extensions.text} />
        </Part>
        <Part id="network" title={network.title}>
          <p>{network.intro}</p>
          {network.items.map(({ title, text }) => (
            <div key={title}>
              <h3 className="font-sans text-base tracking-normal text-ink">{title}</h3>
              <p className="mt-1">{rich(text, MARKS)}</p>
            </div>
          ))}
          <div>
            <h3 className="font-sans text-base tracking-normal text-ink">{network.engineTitle}</h3>
            <p className="mt-1">{rich(network.engine, MARKS)}</p>
          </div>
        </Part>
        <Part id="files" title={files.title}>
          <p>{rich(files.text, MARKS)}</p>
        </Part>
        <Part id="support" title={support.title}>
          <Paragraphs texts={support.text} />
        </Part>
        <Part id="website" title={website.title}>
          <Paragraphs texts={website.text} />
        </Part>
        <Part id="contact" title={contact.title}>
          <Paragraphs texts={contact.text} />
        </Part>
      </div>
    </article>
  );
}

function Part({ id, title, children }: { id: string; title: string; children: ReactNode }) {
  return (
    <section id={id} aria-labelledby={`${id}-title`} className="mt-12 space-y-4">
      <h2 id={`${id}-title`} className="text-[1.4375rem] leading-tight text-ink">
        {title}
      </h2>
      {children}
    </section>
  );
}

function Paragraphs({ texts }: { texts: string[] }) {
  return texts.map((text) => <p key={text}>{rich(text, MARKS)}</p>);
}
