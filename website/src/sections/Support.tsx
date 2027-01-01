import { Icon } from "../components/Icon";
import { useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";
import { PATREON } from "../lib/releases";

export function Support() {
  const { t, locale } = useI18n();
  const { support } = t;
  return (
    <section id="support" aria-labelledby="support-title" className="section border-t border-line">
      <div className="wrap">
        <h2 id="support-title" className="text-h2">
          {support.title}
        </h2>
        <p className="mt-4 max-w-[42rem] text-lead text-soft">{support.text}</p>
        <p className="mt-3 max-w-[42rem] text-soft">{support.unlock}</p>
        <p className="mt-1 max-w-[42rem] text-soft">{support.tiers}</p>
        <p className="mt-7 grid gap-2.5 xs:flex xs:flex-wrap">
          <a href={PATREON} className="btn btn-quiet">
            <Icon name="heart" />
            {support.button}
          </a>
          <a href={addressOf("supporters", locale)} className="btn btn-quiet">
            {support.list}
          </a>
        </p>
        <h3 className="mt-12 text-h3">{support.roadmapTitle}</h3>
        <p className="mt-2 max-w-[42rem] text-sm text-soft">{support.roadmapNote}</p>
        <ul className="mt-4 grid max-w-[52rem] list-disc gap-x-10 gap-y-1.5 pl-5 text-soft marker:text-faint sm:grid-cols-2">
          {support.roadmap.map((item) => (
            <li key={item}>{item}</li>
          ))}
        </ul>
      </div>
    </section>
  );
}
