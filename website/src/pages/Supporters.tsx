import { Icon } from "../components/Icon";
import { Logo } from "../components/Logo";
import { useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";
import { PATREON } from "../lib/releases";
import { SUPPORTERS, TIERS } from "../supporters";

/** How big a name is in each tier. */
const SIZES = {
  admiral: "text-h2 font-display font-semibold",
  captain: "text-h3 font-display font-semibold",
  crew: "text-lead",
  deckhand: "text-base text-soft",
} as const;

export function Supporters() {
  const { t, locale } = useI18n();
  const { supporters: text } = t;
  const listed = TIERS.filter(({ id }) => SUPPORTERS[id].length > 0);
  const button = (
    <a href={PATREON} className="btn btn-primary">
      <Icon name="heart" />
      {text.button}
    </a>
  );

  return (
    <article className="wrap min-h-[70vh] pt-10 pb-20 sm:pt-14 lg:pb-28">
      <h1 className="text-h2">{text.title}</h1>
      <p className="mt-4 max-w-[42rem] text-lead text-soft">{text.intro}</p>
      <p className="mt-2 max-w-[42rem] text-sm text-soft">{text.consent}</p>

      {listed.length === 0 ? (
        /* The ship, waiting for a crew. */
        <section aria-labelledby="empty" className="mt-10 overflow-hidden rounded-lg border border-line text-center">
          <div className="flex justify-center border-b border-faint px-6 py-10">
            <Logo className="size-24" />
          </div>
          <div className="grid justify-items-center bg-band px-6 py-10">
            <h2 id="empty" className="text-h3">
              {text.emptyTitle}
            </h2>
            <p className="mt-2 text-soft">{text.emptyText}</p>
            {/* The tiers, waiting for their names. */}
            <ul className="my-6 grid w-full max-w-[40rem] grid-cols-2 gap-3 sm:grid-cols-4">
              {TIERS.map(({ id, name }) => (
                <li key={id} className="rounded-md border border-dashed border-line-strong px-3 py-4 font-mono text-sm text-soft">
                  {name}
                </li>
              ))}
            </ul>
            {button}
          </div>
        </section>
      ) : (
        <>
          <div className="mt-10 divide-y divide-line border-y border-line">
            {listed.map(({ id, name }) => (
              <section key={id} aria-labelledby={id} className="py-8">
                <h2 id={id} className="font-mono text-sm tracking-normal text-soft">
                  {name}
                </h2>
                <ul className="mt-3 flex flex-wrap gap-x-8 gap-y-2">
                  {SUPPORTERS[id].map((person, index) => (
                    <li key={index} className={`wrap-anywhere ${SIZES[id]}`}>
                      {person}
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </div>
          <p className="mt-8 grid xs:flex">{button}</p>
        </>
      )}
      <p className="mt-6 text-sm">
        <a className="link inline-flex min-h-9 items-center pointer-coarse:min-h-11" href={`${addressOf("home", locale)}#support`}>
          {text.back}
        </a>
      </p>
    </article>
  );
}
