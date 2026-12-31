/** The detailed logo of the program on its blue (public/favicon.svg, also the icon of the tab). The only logo of the site: there is no simplified one. */
export function Logo({ className }: { className?: string }) {
  return <img src={`${import.meta.env.BASE_URL}favicon.svg`} width={36} height={36} alt="" className={className} />;
}
