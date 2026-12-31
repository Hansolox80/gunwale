/** A shortcut of the browser: Ctrl on Windows and Linux, Cmd on a Mac. */
export function Keys({ children }: { children: string }) {
  const style = "font-mono text-[0.86em] whitespace-nowrap rounded-sm border border-line-strong px-1.5 py-0.5";
  return (
    <>
      <kbd className={style} data-for-os="windows linux other">
        {children}
      </kbd>
      <kbd className={style} data-for-os="macos">
        {children.replace("Ctrl", "Cmd")}
      </kbd>
    </>
  );
}
