// Helpers shared by the list pages (History, Bookmarks, Downloads, Passwords),
// Statistics and the overlay (downloads popover): formatting, site icons,
// row buttons, search field and page start-up.
// Everything is built with DOM APIs and textContent: titles and URLs come
// from websites and are never parsed as HTML.
(function () {
  "use strict";

  var MB = window.MB;

  // 16px, 1.5 stroke. Each icon is parsed once and then cloned.
  var ICONS = {
    file: '<path d="M4.5 2.5h4.6l2.4 2.4v8.6h-7Z"/><path d="M9 2.5V5h2.5"/>',
    folder: '<path d="M2.5 4.8a1 1 0 0 1 1-1h2.7l1.3 1.4h5a1 1 0 0 1 1 1v5.3a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1Z"/>',
    bookmark: '<path d="M4.5 2.5h7a.5.5 0 0 1 .5.5v10.2l-4-2.6-4 2.6V3a.5.5 0 0 1 .5-.5Z"/>',
    inbox: '<path d="M2.5 9.5 4 3.5h8l1.5 6v2.5a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1Z"/><path d="M2.5 9.5h3.2l1 1.5h2.6l1-1.5h3.2"/>',
    edit: '<path d="m10.6 3.2 2.2 2.2-7 7H3.6v-2.2Z"/>',
    close: '<path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/>',
    trash: '<path d="M3 4.5h10M6 4.5V3.2a.7.7 0 0 1 .7-.7h2.6a.7.7 0 0 1 .7.7v1.3M4.4 4.5l.6 8a1 1 0 0 0 1 1h4a1 1 0 0 0 1-1l.6-8"/>',
    pause: '<path d="M5.5 3.5v9M10.5 3.5v9"/>',
    play: '<path d="M5.2 3.6 12.2 8l-7 4.4Z"/>',
    retry: '<path d="M13 8a5 5 0 1 1-1.6-3.7"/><path d="M12.2 2v2.9H9.3"/>',
    copy: '<rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 5.5V4A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5"/>',
    check: '<path d="M3.2 8.4 6.5 11.7 12.8 4.6"/>',
    search: '<circle cx="7" cy="7" r="4.25"/><path d="m10.2 10.2 3.3 3.3"/>',
    pin: '<path d="M5.6 2.5h4.8M6.3 2.5v3.8L4.2 8.9h7.6L9.7 6.3V2.5M8 8.9v4.6"/>',
    star: '<path d="m8 2.4 1.7 3.5 3.9.5-2.8 2.7.7 3.8L8 11.1l-3.5 1.8.7-3.8-2.8-2.7 3.9-.5Z"/>',
    block: '<circle cx="8" cy="8" r="5.5"/><path d="m4.2 4.2 7.6 7.6"/>',
    compare: '<path d="M8 2v12M5.5 4H3v8h2.5M10.5 4H13v8h-2.5"/>',
    external: '<path d="M9 2.8h4.2V7M13 3 7.6 8.4M11.5 9.2v3a1 1 0 0 1-1 1H3.8a1 1 0 0 1-1-1V5.5a1 1 0 0 1 1-1h3"/>',
    export: '<path d="M8 2.5v7.6M4.9 7.2 8 10.3l3.1-3.1M2.8 13.3h10.4"/>',
    clock: '<path d="M2.9 6.4a5.4 5.4 0 1 1-.2 2.7M2.6 3.3v3.2h3.2"/><path d="M8.1 5.2V8l2 1.3"/>',
    eye: '<path d="M1.8 8S4 3.8 8 3.8 14.2 8 14.2 8 12 12.2 8 12.2 1.8 8 1.8 8Z"/><circle cx="8" cy="8" r="1.8"/>',
    eyeOff: '<path d="M6.3 4.1A6.3 6.3 0 0 1 8 3.8C12 3.8 14.2 8 14.2 8a11 11 0 0 1-1.7 2.2M9.9 11.9a6 6 0 0 1-1.9.3C4 12.2 1.8 8 1.8 8a11 11 0 0 1 2.6-3M2.5 2.5l11 11"/>',
  };
  var iconCache = {};

  function icon(name) {
    var node = iconCache[name];
    if (!node) {
      var tpl = document.createElement("template");
      tpl.innerHTML = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true">' + ICONS[name] + "</svg>";
      node = iconCache[name] = tpl.content.firstChild;
    }
    return node.cloneNode(true);
  }

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  }

  function button(cls, text, onClick) {
    var b = el("button", cls, text);
    b.type = "button";
    if (onClick) b.addEventListener("click", onClick);
    return b;
  }

  // Icon-only row button with an accessible name.
  function iconButton(name, titleKey, onClick, guard) {
    var b = button("row-action", null, (guard || MB.single)(onClick));
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.appendChild(icon(name));
    return b;
  }

  // The × of a row. Whoever uses the keyboard goes on from the row that takes its place.
  function removeButton(titleKey, onRemove) {
    var b = iconButton("close", titleKey, function (e) {
      var rows = document.getElementsByClassName("list-row");
      var at = Array.prototype.indexOf.call(rows, b.closest(".list-row"));
      onRemove();
      var next = e.detail === 0 && rows[Math.min(at, rows.length - 1)];
      var buttons = next ? next.querySelectorAll(".row-action") : [];
      if (buttons.length) buttons[buttons.length - 1].focus();
    }, MB.eachRow);
    return b;
  }

  // ---------- Formatting ----------

  function locale() {
    return (MB.meta && MB.meta.language) || "en";
  }

  // "3.9", "124": one decimal below 100, in the user's number format.
  function round(n) {
    n = n >= 100 ? Math.round(n) : Math.round(n * 10) / 10;
    return n.toLocaleString(locale(), { useGrouping: false });
  }

  function formatBytes(n) {
    n = Number(n) || 0;
    if (n < 1024) return MB.t("downloads.bytes", { n: n });
    if (n < 1024 * 1024) return MB.t("downloads.kb", { n: round(n / 1024) });
    if (n < 1024 * 1024 * 1024) return MB.t("downloads.mb", { n: round(n / (1024 * 1024)) });
    return MB.t("downloads.gb", { n: round(n / (1024 * 1024 * 1024)) });
  }

  function formatSpeed(bps) {
    var n = Number(bps) || 0;
    if (n <= 0) return "";
    if (n < 1024) return MB.t("downloads.speedBps", { n: Math.round(n) });
    if (n < 1024 * 1024) return MB.t("downloads.speedKbps", { n: round(n / 1024) });
    return MB.t("downloads.speedMbps", { n: round(n / (1024 * 1024)) });
  }

  function formatEta(secs) {
    var n = Number(secs);
    if (!isFinite(n) || n <= 0) return "";
    if (n < 60) return MB.t("downloads.etaSeconds", { n: Math.max(1, Math.round(n)) });
    return MB.t("downloads.etaMinutes", { n: Math.ceil(n / 60) });
  }

  // Fraction done (0..1) or null when the size is unknown.
  function downloadFraction(item) {
    if (!item.total || item.total <= 0) return null;
    return Math.max(0, Math.min(1, item.received / item.total));
  }

  // Whether bytes are coming: not before the first one, and not after the last.
  function downloadMoves(item) {
    return item.received > 0 && item.received !== item.total;
  }

  // "3.2 MB of 10 MB", or "3.2 MB" when the size is unknown. Otherwise, what the download waits for.
  function downloadProgress(item) {
    if (item.state === "inProgress" && !downloadMoves(item)) {
      return MB.t(item.received ? "downloads.stateChecking" : "downloads.stateWaiting");
    }
    return item.total
      ? MB.t("downloads.progress", { received: formatBytes(item.received), total: formatBytes(item.total) })
      : MB.t("downloads.progressUnknown", { received: formatBytes(item.received) });
  }

  // "Downloading… · 3.2 MB of 10 MB", "Done · 10 MB", "Failed".
  function downloadStatus(item) {
    switch (item.state) {
      case "inProgress":
        return MB.t("downloads.stateInProgress") + " · " + downloadProgress(item);
      case "completed":
        return MB.t("downloads.stateCompleted") + " · " + formatBytes(item.total || item.received);
      case "failed":
        return MB.t("downloads.stateFailed");
      case "cancelled":
        return MB.t("downloads.stateCancelled");
      case "elsewhere":
        return MB.t("downloads.elsewhere");
      default:
        return "";
    }
  }

  // ---------- Links and site icons ----------

  // Only real web addresses become links.
  function safeHref(url) {
    return typeof url === "string" && /^https?:\/\//i.test(url) ? url : null;
  }

  // A monogram tile with the favicon fading in on top once it has loaded,
  // so rows never shift and missing icons fall back quietly. Only icons
  // served by the browser itself are loaded.
  function siteIcon(url, title, favicon) {
    var box = el("span", "site-icon");
    box.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(url) || title || "")));
    box.setAttribute("aria-hidden", "true");
    box.appendChild(el("span", "mono", MB.monogram(title, url)));
    if (typeof favicon === "string" && MB.isInternal(favicon)) {
      var img = new Image();
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("load", function () { box.classList.add("has-favicon"); });
      img.addEventListener("error", function () { img.remove(); });
      img.src = favicon;
      box.appendChild(img);
    }
    return box;
  }

  // ---------- Dates ----------

  function startOfDay(date) {
    return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  }

  // A time that no calendar has would make the whole list fail: it counts as the oldest one.
  function dateOf(seconds) {
    var date = new Date(seconds * 1000);
    return isNaN(date.getTime()) ? new Date(0) : date;
  }

  function dayKey(seconds) {
    return startOfDay(dateOf(seconds));
  }

  // Group label for a Unix time (seconds): Today, Yesterday or a date.
  function dayLabel(seconds) {
    var date = dateOf(seconds);
    var now = new Date();
    var day = startOfDay(date);
    if (day === startOfDay(now)) return MB.t("history.today");
    if (day === new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1).getTime()) {
      return MB.t("history.yesterday");
    }
    var opts = { weekday: "long", month: "long", day: "numeric" };
    if (date.getFullYear() !== now.getFullYear()) opts.year = "numeric";
    var text = date.toLocaleDateString(locale(), opts);
    return text.charAt(0).toUpperCase() + text.slice(1);
  }

  function timeLabel(seconds) {
    return dateOf(seconds).toLocaleTimeString(locale(), { hour: "numeric", minute: "2-digit" });
  }

  // ---------- Page chrome ----------

  // Runs `onChange(text)` shortly after typing stops; Escape clears the field.
  function bindSearch(input, onChange) {
    var timer = null;
    function run() {
      clearTimeout(timer);
      onChange(input.value.trim());
    }
    input.addEventListener("input", function () {
      clearTimeout(timer);
      timer = setTimeout(run, 90);
    });
    input.addEventListener("keydown", function (e) {
      if (e.key !== "Escape" || !input.value) return;
      e.stopPropagation();
      input.value = "";
      run();
    });
  }

  function renderNav(current) {
    var nav = document.getElementById("page-nav");
    if (!nav) return;
    var pages = (MB.meta && MB.meta.pages) || {};
    nav.textContent = "";
    ["history", "bookmarks", "downloads", "passwords", "settings"].forEach(function (name) {
      if (!pages[name] && name !== current) return;
      var a = el("a", null, MB.t("pages." + name));
      if (pages[name]) a.href = pages[name];
      if (name === current) a.setAttribute("aria-current", "page");
      nav.appendChild(a);
    });
  }

  // Common start-up for an internal page: title, strings, navigation, live
  // locale and appearance. `render` runs again after a language change and
  // `onMessage` receives everything that is not handled here.
  function initPage(name, render, onMessage) {
    function text() {
      document.title = MB.t(name + ".title");
      renderNav(name);
    }
    MB.applyI18n();
    text();
    window.mbOnLocaleChange = function () {
      text();
      render();
    };
    window.mbReceive = function (msg) {
      if (!msg) return;
      if (msg.type === "locale" && msg.strings) {
        MB.setLocale(msg.strings, msg.meta || {});
        return;
      }
      if (msg.appearance) MB.applyAppearance(msg.appearance);
      if (msg.type === "readFailed") {
        var note = document.getElementById("empty") || document.getElementById("stats-none");
        note.textContent = MB.t("pages.readFailed");
        note.hidden = false;
        return;
      }
      onMessage(msg);
    };
  }

  window.MBList = {
    el: el,
    icon: icon,
    button: button,
    iconButton: iconButton,
    removeButton: removeButton,
    formatBytes: formatBytes,
    formatSpeed: formatSpeed,
    formatEta: formatEta,
    downloadFraction: downloadFraction,
    downloadMoves: downloadMoves,
    downloadProgress: downloadProgress,
    downloadStatus: downloadStatus,
    safeHref: safeHref,
    siteIcon: siteIcon,
    dayLabel: dayLabel,
    dayKey: dayKey,
    timeLabel: timeLabel,
    bindSearch: bindSearch,
    initPage: initPage,
  };
})();
