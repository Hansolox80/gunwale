interface MarkProps {
  className?: string;
}

/** The official ship on the blue of the program's icon, with lines that stay clear at this size. Also the icon of the tab. */
export function AppIcon({ className }: MarkProps) {
  return <img src={`${import.meta.env.BASE_URL}favicon.svg`} width={36} height={36} alt="" className={className} />;
}

/** The official ship, from assets/icons/ship-mark.svg. For 28 px and more. */
export function Ship({ className }: MarkProps) {
  return (
    <svg
      viewBox="0 0 64 64"
      fill="none"
      stroke="currentColor"
      strokeWidth={2.1}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
    >
      <path d="M27.5 8.5v21.5M27.5 10.2c-2.6 1.1-5.2.3-7.6.6l1.7 2.2-1.9 2.1c2.5-.3 5.1.5 7.8-.6M17.2 15.8l20.2 3.1M27.5 11.8l-7.2 4.5M27.5 11.8l7.5 6.4M19.2 16.5c2.2 5.4 2.5 10.6-.4 16.4M35.6 19.2c1.9 4.5 1.7 8.4-.8 12.1M18.8 32.9c5.2-3.4 11.4-3.6 16-1.6M19.8 18.2c-1.8 6.5-4.3 12-7.1 16.3M8.5 34.8l6.8-1.9v7.8l-6.4 1.6-.4-7.5ZM11 34.1v6.2M13.2 33.5v6.4M15.3 36.2c1.8.4 4.1.6 6.4.4M22.2 33.8v7.6M22.2 35.8c9.2-2.2 18.8-6.6 28.4-14.2l2.1 2.2c-.2 2.4-.2 4.8.1 6.8-9.6 7.4-19.6 11.6-30.6 13.4M22.2 41.2c9.5-1.8 19.2-6 29.4-13.2M26.5 34.7v5.2M31.2 33.1v5.3M35.9 31.1v5.2M40.6 28.7v5.2M45.2 25.8v5.2M49.2 22.8v5.1M9.4 42.3c1.2 4.8 3.1 8.4 5.9 10.6M11.6 46.5c10.6-.2 21.8-3.6 32.6-9.8M13.8 50.4c10.2-.4 20.6-3.4 29.8-8.8M44.2 36.6l-4.6 16.9M47.8 34.2l-4.5 18.9M52.4 30.8c-.4 8.2-3.2 15.6-8.6 22.1M5.5 53.5c4.6 1.8 9.2 1.8 13.8-.3 3.9-1.8 7.5-2.1 10.6-.2-2.3.5-3.4 1.6-3.1 3.1 4.2-2.4 8.9-2.2 13.6.4 3.5 1.9 7.8 1.6 12.1-.9 2.3-1.3 4.3-1.3 6-.1M12.2 57.6c4.8-1.4 9.5-.8 13.9 1.6M35.4 58.6c4.3-1.8 8.8-1.5 13.4.5" />
      <circle cx="11.6" cy="40.8" r="1.4" strokeWidth={1.6} />
    </svg>
  );
}

/** The same ship without the inner lines, from assets/icons/ship-mark-small.svg. For 16 to 24 px. */
export function SmallShip({ className }: MarkProps) {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="currentColor"
      stroke="currentColor"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
    >
      <path d="M6.7 1.4v7.4" strokeWidth={1.1} />
      <path d="M6.7 1.2l-2.1.5 2.1.7Z" strokeWidth={0.5} />
      <path
        stroke="none"
        d="M4.3 3.1l5.1.8c.7 1.4.7 2.8 0 4.1-1.9-.6-3.9-.5-6 .4 1.1-1.7 1.4-3.5.9-5.3ZM1.7 8.6l.9 3.9c4.6.9 8.8-1.3 11.6-6.6-2.7 2.2-5.7 3.3-8.9 3.5l-1.3-1Z"
      />
      <path fill="none" strokeWidth={1.1} d="M1 14.2c1.5.7 2.9.7 4.3 0 1.5-.7 2.9-.7 4.4 0 1.5.7 3 .7 5.3-.2" />
    </svg>
  );
}
