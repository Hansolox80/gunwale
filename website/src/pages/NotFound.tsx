import { Logo } from "../components/Logo";
import { useI18n } from "../lib/i18n";
import { addressOf } from "../lib/pages";

export function NotFound() {
  const { t, locale } = useI18n();
  const { notFound } = t;
  const home = addressOf("home", locale);
  return (
    <section aria-labelledby="title" className="wrap grid min-h-[70vh] content-center py-16">
      <Logo className="size-16" />
      <h1 id="title" className="mt-6 text-h2">
        {notFound.title}
      </h1>
      <p className="mt-3 text-lead text-soft">{notFound.text}</p>
      <p className="mt-7 grid gap-2.5 xs:flex">
        <a href={home} className="btn btn-primary">
          {notFound.home}
        </a>
        <a href={`${home}#downloads`} className="btn btn-quiet">
          {notFound.downloads}
        </a>
      </p>
    </section>
  );
}
