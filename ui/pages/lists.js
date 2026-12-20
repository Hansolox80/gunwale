// Helpers shared by the History, Bookmarks and Downloads pages and by the
// overlay (downloads popover): sizes, dates, site icons and the page header.
// Everything is built with DOM APIs and textContent: titles and URLs come
// from websites and are never parsed as HTML.
(function () {
  "use strict";

  var MB = window.MB;

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  }

  function round(n) {
    return n >= 100 ? Math.round(n).toString() : (Math.round(n * 10) / 10).toString();
  }

  function formatBytes(n) {
    n = Number(n) || 0;
    if (n < 1024) return MB.t("downloads.bytes", { n: n });
    if (n < 1024 * 1024) return MB.t("downloads.kb", { n: round(n / 1024) });
    if (n < 1024 * 1024 * 1024) return MB.t("downloads.mb", { n: round(n / (1024 * 1024)) });
    return MB.t("downloads.gb", { n: round(n / (1024 * 1024 * 1024)) });
  }

  // Fraction done (0..1) or null when the size is unknown.
  function downloadFraction(item) {
    if (!item.total || item.total <= 0) return null;
    return Math.max(0, Math.min(1, item.received / item.total));
  }

  // "Downloading… · 3.2 MB of 10 MB", "Done · 10 MB", "Failed".
  function downloadStatus(item) {
    switch (item.state) {
      case "inProgress": {
        var progress = item.total
          ? MB.t("downloads.progress", { received: formatBytes(item.received), total: formatBytes(item.total) })
          : MB.t("downloads.progressUnknown", { received: formatBytes(item.received) });
        return MB.t("downloads.stateInProgress") + " · " + progress;
      }
      case "completed":
        return MB.t("downloads.stateCompleted") + " · " + formatBytes(item.total || item.received);
      case "failed":
        return MB.t("downloads.stateFailed");
      case "cancelled":
        return MB.t("downloads.stateCancelled");
      default:
        return "";
    }
  }

  // Only real web addresses become links.
  function safeHref(url) {
    return typeof url === "string" && /^https?:\/\//i.test(url) ? url : null;
  }

  // Our favicon URLs only (served by the browser itself).
  function safeFavicon(url) {
    return typeof url === "string" && MB.isInternal(url) ? url : null;
  }

  // A monogram tile with the favicon fading in on top once it has loaded,
  // so rows never shift and missing icons fall back quietly.
  function siteIcon(url, title, favicon) {
    var box = el("span", "site-icon");
    var letter = el("span", "mono", MB.monogram(title, url));
    box.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(url) || title || "")));
    box.appendChild(letter);
    var src = safeFavicon(favicon);
    if (src) {
      var img = new Image();
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("load", function () { box.classList.add("has-favicon"); });
      img.addEventListener("error", function () { img.remove(); });
      img.src = src;
      box.appendChild(img);
    }
    return box;
  }

  function locale() {
    return (MB.meta && MB.meta.language) || "en";
  }

  function startOfDay(date) {
    return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  }

  // Group label for a Unix time (seconds): Today, Yesterday or a date.
  function dayLabel(seconds) {
    var date = new Date(seconds * 1000);
    var today = startOfDay(new Date());
    var day = startOfDay(date);
    if (day === today) return MB.t("history.today");
    if (day === today - 86400000) return MB.t("history.yesterday");
    var opts = { weekday: "long", month: "long", day: "numeric" };
    if (date.getFullYear() !== new Date().getFullYear()) opts.year = "numeric";
    try {
      return date.toLocaleDateString(locale(), opts);
    } catch (_) {
      return date.toDateString();
    }
  }

  function dayKey(seconds) {
    return startOfDay(new Date(seconds * 1000));
  }

  function timeLabel(seconds) {
    try {
      return new Date(seconds * 1000).toLocaleTimeString(locale(), { hour: "numeric", minute: "2-digit" });
    } catch (_) {
      return "";
    }
  }

  function debounce(fn, ms) {
    var timer = null;
    return function () {
      var args = arguments;
      clearTimeout(timer);
      timer = setTimeout(function () { fn.apply(null, args); }, ms);
    };
  }

  // Header navigation shared by the list pages.
  function pageNav(current) {
    var nav = document.getElementById("page-nav");
    if (!nav) return;
    var pages = (MB.meta && MB.meta.pages) || {};
    ["history", "bookmarks", "downloads", "settings"].forEach(function (name) {
      var a = el("a", name === current ? "active" : "", MB.t("pages." + name));
      if (pages[name]) a.href = pages[name];
      if (name === current) a.setAttribute("aria-current", "page");
      nav.appendChild(a);
    });
  }

  // Common start-up for a list page: title, strings, header navigation.
  function initPage(name) {
    document.title = MB.t(name + ".title");
    MB.applyI18n();
    pageNav(name);
  }

  window.MBList = {
    el: el,
    formatBytes: formatBytes,
    downloadFraction: downloadFraction,
    downloadStatus: downloadStatus,
    safeHref: safeHref,
    siteIcon: siteIcon,
    dayLabel: dayLabel,
    dayKey: dayKey,
    timeLabel: timeLabel,
    debounce: debounce,
    initPage: initPage,
  };
})();
