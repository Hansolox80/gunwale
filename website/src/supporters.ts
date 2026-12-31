/*
  The people on /supporters, in the four languages.

  Only who asked to be listed, written the way the person chose (a full name, a
  first name, a nickname). To add one, write one line inside the tier:

    admiral: [
      "Name as the person chose it",
    ],

  Then build and publish the site. A tier with no name is not shown.
*/

/** In the order of the page: the first one stands out the most. The names are the ones on Patreon. */
export const TIERS = [
  { id: "admiral", name: "Admiral" },
  { id: "captain", name: "Captain" },
  { id: "crew", name: "Crew" },
  { id: "deckhand", name: "Deckhand" },
] as const;

export const SUPPORTERS: Record<(typeof TIERS)[number]["id"], readonly string[]> = {
  admiral: [
  ],
  captain: [
  ],
  crew: [
  ],
  deckhand: [
  ],
};
