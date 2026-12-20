// Small helpers shared by the top bar and internal pages: translations,
// the IPC bridge and appearance (accent colour, corners, density).
(function () {
  "use strict";

  var STRINGS = window.MB_I18N || {};
  var META = window.MB_META || {};

  function lookup(key) {
    var node = STRINGS;
    var parts = key.split(".");
    for (var i = 0; i < parts.length; i++) {
      if (node == null || typeof node !== "object") return null;
      node = node[parts[i]];
    }
    return typeof node === "string" ? node : null;
  }

  // t("newtab.badgeOther", { count: 3 }) -> "3 tabs sleeping · ..."
  function t(key, vars) {
    var text = lookup(key);
    if (text === null) return key;
    if (vars) {
      text = text.replace(/\{(\w+)\}/g, function (m, name) {
        return Object.prototype.hasOwnProperty.call(vars, name) ? String(vars[name]) : m;
      });
    }
    return text;
  }

  // Simple English-style plural: uses "<key>One" for 1, "<key>Other" otherwise.
  function plural(key, count, vars) {
    var all = Object.assign({ count: count }, vars || {});
    return t(key + (count === 1 ? "One" : "Other"), all);
  }

  function applyI18n(root) {
    root = root || document;
    root.querySelectorAll("[data-i18n]").forEach(function (el) {
      el.textContent = t(el.getAttribute("data-i18n"));
    });
    root.querySelectorAll("[data-i18n-placeholder]").forEach(function (el) {
      el.setAttribute("placeholder", t(el.getAttribute("data-i18n-placeholder")));
    });
    root.querySelectorAll("[data-i18n-title]").forEach(function (el) {
      var label = t(el.getAttribute("data-i18n-title"));
      el.setAttribute("title", label);
      el.setAttribute("aria-label", label);
    });
  }

  function send(message) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(message));
    }
  }

  function hexToRgb(hex) {
    var m = /^#([0-9a-f]{6})$/i.exec(hex || "");
    if (!m) return null;
    var n = parseInt(m[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  // Pick black or white text for a background colour (WCAG relative luminance).
  function contrastText(rgb) {
    var lin = rgb.map(function (c) {
      c /= 255;
      return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    });
    var lum = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
    return lum > 0.45 ? "#0d0f12" : "#ffffff";
  }

  function applyAppearance(a) {
    if (!a) return;
    var root = document.documentElement;
    var rgb = hexToRgb(a.accentColor);
    if (rgb) {
      root.style.setProperty("--accent", a.accentColor);
      root.style.setProperty("--accent-rgb", rgb.join(", "));
      root.style.setProperty("--accent-contrast", contrastText(rgb));
    }
    root.dataset.corners = a.cornerStyle || "balanced";
    root.dataset.density = a.density || "comfortable";
    root.dataset.layout = a.layout || "standard";
  }

  function hostOf(url) {
    try {
      return new URL(url).hostname.replace(/^www\./, "");
    } catch (_) {
      return "";
    }
  }

  // First letter of the site name, for monogram icons.
  function monogram(title, url) {
    var source = hostOf(url) || title || "?";
    var ch = source.trim().charAt(0);
    return ch ? ch.toUpperCase() : "?";
  }

  // Stable, muted hue per site so monograms are easy to tell apart.
  function hueFor(text) {
    var h = 0;
    for (var i = 0; i < text.length; i++) h = (h * 31 + text.charCodeAt(i)) >>> 0;
    return h % 360;
  }

  // Internal URLs, in display form (scheme://host) or in the form WebView2
  // loads them (https://scheme.host).
  function isInternal(url) {
    if (typeof url !== "string" || !META.scheme) return false;
    var lower = url.toLowerCase();
    return lower.indexOf(META.scheme + "://") === 0 ||
      lower.indexOf("https://" + META.scheme + ".") === 0 ||
      lower.indexOf("http://" + META.scheme + ".") === 0;
  }

  window.MB = {
    t: t,
    plural: plural,
    applyI18n: applyI18n,
    send: send,
    applyAppearance: applyAppearance,
    hostOf: hostOf,
    monogram: monogram,
    hueFor: hueFor,
    isInternal: isInternal,
    meta: META,
    isMac: /Mac/.test(navigator.platform || ""),
  };
})();
