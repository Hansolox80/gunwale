// Keyboard shortcut table shared by the top bar, the overlay and every tab.
//
// The top bar and the overlay load this file with a <script> tag. For tabs,
// Rust wraps the same source inside a closure together with the per-tab
// secret token, so nothing here becomes visible to websites (see
// src/webview.rs).
//
// Returns an action name understood by Rust (src/ipc.rs `Shortcut`) or null.
function mbResolveShortcut(e, isMac) {
  var key = e.key || "";
  var code = e.code || "";
  var mod = isMac ? e.metaKey : e.ctrlKey;

  if (key === "Escape" && !e.ctrlKey && !e.metaKey && !e.altKey) return "escape";
  if (key === "F11") return "toggle-fullscreen";
  if (key === "F6" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) return "focus-address-bar";
  if (key === "F5" && !e.altKey) return "reload";
  if (key === "F3" && !e.altKey) return "find";

  // Ctrl+Tab / Ctrl+PageDown cycle tabs on every platform.
  if (e.ctrlKey && !e.altKey && (key === "Tab" || code === "Tab")) {
    return e.shiftKey ? "previous-tab" : "next-tab";
  }
  if (e.ctrlKey && !e.altKey && !e.shiftKey) {
    if (key === "PageDown") return "next-tab";
    if (key === "PageUp") return "previous-tab";
  }

  if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
    if (key === "ArrowLeft") return "back";
    if (key === "ArrowRight") return "forward";
  }
  if (isMac && mod && !e.altKey && !e.shiftKey) {
    if (key === "[") return "back";
    if (key === "]") return "forward";
  }

  // Ctrl+Alt+S (Cmd+Alt+S on macOS) toggles Split View without colliding with Save Page.
  if (mod && e.altKey && !e.shiftKey && (key.toLowerCase() === "s" || code === "KeyS")) {
    return "toggle-split";
  }

  if (!mod || e.altKey) return null;

  // Zoom: "+" usually needs Shift, so check it before the Shift shortcuts.
  if (key === "+" || key === "=" || code === "NumpadAdd") return "zoom-in";
  if (key === "-" || key === "_" || code === "NumpadSubtract") return "zoom-out";
  if (!e.shiftKey && (key === "0" || code === "Digit0" || code === "Numpad0")) return "zoom-reset";

  var letter = key.length === 1 ? key.toLowerCase() : "";
  if (!letter && /^Key[A-Z]$/.test(code)) letter = code.charAt(3).toLowerCase();
  if (e.shiftKey) {
    if (letter === "t") return "reopen-closed-tab";
    if (letter === "n") return "new-private-window";
    if (letter === "o") return "open-bookmarks";
    if (letter === "a") return "tab-search";
    if (letter === "b") return "toggle-bookmarks-bar";
    if (isMac && letter === "j") return "open-downloads";
    return null;
  }

  // Letters follow the user's keyboard layout (e.key); digits use the
  // physical key (e.code) so layouts like AZERTY still work.
  switch (letter) {
    case "t": return "new-tab";
    case "w": return "close-tab";
    case "l": return "focus-address-bar";
    case "r": return "reload";
    case "f": return "find";
    case "p": return "print";
    case "d": return "bookmark-page";
    case "b": return "toggle-sidebar";
    case ",": return "open-settings";
  }
  if (isMac ? letter === "y" : letter === "h") return "open-history";
  if (!isMac && letter === "j") return "open-downloads";
  if (code === "Comma") return "open-settings";
  var digit = /^Digit([1-9])$/.exec(code) || /^Numpad([1-9])$/.exec(code);
  if (digit) return digit[1] === "9" ? "last-tab" : "tab-" + digit[1];
  return null;
}
