import { type KeyboardEvent, useRef } from "react";

interface Props<Id extends string> {
  /** What the tabs choose, for screen readers. */
  label: string;
  /** Ids of the elements: `{name}-tab-{id}` for the tabs. */
  name: string;
  tabs: { id: Id; text: string }[];
  /** The id of the panel that a tab shows. */
  panelOf: (id: Id) => string;
  value: Id;
  onChange: (id: Id) => void;
  className?: string;
}

/** A row of text tabs. Arrows, Home and End move between them, as in any tab list. */
export function Tabs<Id extends string>({ label, name, tabs, panelOf, value, onChange, className = "" }: Props<Id>) {
  const list = useRef<HTMLDivElement>(null);

  function onKeyDown(event: KeyboardEvent) {
    const current = tabs.findIndex(({ id }) => id === value);
    const last = tabs.length - 1;
    const next = {
      ArrowRight: current === last ? 0 : current + 1,
      ArrowLeft: current === 0 ? last : current - 1,
      Home: 0,
      End: last,
    }[event.key];
    const tab = next === undefined ? undefined : tabs[next];
    if (!tab) return;
    event.preventDefault();
    onChange(tab.id);
    list.current?.querySelector<HTMLElement>(`#${name}-tab-${tab.id}`)?.focus();
  }

  return (
    <div ref={list} role="tablist" aria-label={label} data-when="live" className={`tabs ${className}`} onKeyDown={onKeyDown}>
      {tabs.map(({ id, text }) => (
        <button
          key={id}
          type="button"
          role="tab"
          id={`${name}-tab-${id}`}
          aria-selected={id === value}
          aria-controls={panelOf(id)}
          tabIndex={id === value ? 0 : -1}
          onClick={() => onChange(id)}
        >
          {text}
        </button>
      ))}
    </div>
  );
}
