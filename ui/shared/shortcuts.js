// Keyboard shortcut table shared by the top bar and every tab.
//
// The top bar loads this file with a <script> tag. For tabs, Rust wraps the
// same source inside a closure together with the per-tab secret token, so
// nothing here becomes visible to websites (see src/webview.rs).
//
// Returns an action name understood by Rust (src/ipc.rs `Shortcut`) or null.
function mbResolveShortcut(e, isMac) {
  var key = e.key || "";
  var code = e.code || "";
  var mod = isMac ? e.metaKey : e.ctrlKey;

  if (key === "F11") return "toggle-fullscreen";
  if (key === "F5" && !e.altKey) return "reload";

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

  if (!mod || e.altKey) return null;

  var letter = key.length === 1 ? key.toLowerCase() : "";
  if (e.shiftKey) {
    return letter === "t" || (!letter && code === "KeyT") ? "reopen-closed-tab" : null;
  }

  // Letters follow the user's keyboard layout (e.key); digits use the
  // physical key (e.code) so layouts like AZERTY still work.
  switch (letter) {
    case "t": return "new-tab";
    case "w": return "close-tab";
    case "l": return "focus-address-bar";
    case "r": return "reload";
    case ",": return "open-settings";
  }
  if (code === "Comma") return "open-settings";
  var digit = /^Digit([1-9])$/.exec(code) || /^Numpad([1-9])$/.exec(code);
  if (digit) return digit[1] === "9" ? "last-tab" : "tab-" + digit[1];
  return null;
}
