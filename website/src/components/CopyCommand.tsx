import { useEffect, useRef, useState } from "react";
import { fill, useI18n } from "../lib/i18n";
import { Icon } from "./Icon";

/** A command to paste in a terminal. A long one scrolls inside its own box. */
export function CopyCommand({ command, label }: { command: string; label?: string }) {
  const { downloads } = useI18n().t;
  const code = useRef<HTMLElement>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(timer);
  }, [copied]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setCopied(true);
    } catch {
      // Not allowed (an http address, for example): select it, so Ctrl+C is enough.
      if (code.current) getSelection()?.selectAllChildren(code.current);
    }
  }

  return (
    <div>
      {label && <p className="mb-1 text-xs text-soft">{label}</p>}
      <div className="flex items-stretch rounded-md border border-line bg-band text-ink">
        <pre className="command min-w-0 flex-1 overflow-x-auto py-3 pr-6 pl-3 font-mono text-xs" tabIndex={0}>
          <code ref={code} className="text-[1em] whitespace-pre">
            {command}
          </code>
        </pre>
        <button
          type="button"
          data-when="live"
          onClick={copy}
          aria-label={copied ? downloads.copied : fill(downloads.copyLabel, { command })}
          className="flex min-h-11 min-w-11 items-center justify-center gap-1.5 border-l border-line px-3 text-xs font-medium text-soft transition-colors hover:text-ink sm:min-w-24"
        >
          <Icon name={copied ? "check" : "copy"} className={copied ? "size-4 text-good" : "size-4"} />
          <span className="max-sm:hidden">{copied ? downloads.copied : downloads.copy}</span>
        </button>
      </div>
      <span role="status" className="sr-only">
        {copied ? downloads.copied : ""}
      </span>
    </div>
  );
}
