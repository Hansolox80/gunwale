// Small helpers shared by the top bar and internal pages: translations,
// the IPC bridge and appearance (theme, accent colour, corners, density).
(function () {
  "use strict";

  var STRINGS = window.MB_I18N || {};
  var META = window.MB_META || {};
  var IS_MAC = /Mac/.test(navigator.platform || "");
  var lastColors = "";

  if (META.language && document.documentElement) {
    document.documentElement.lang = META.language;
  }

  function lookup(key) {
    var node = STRINGS;
    var parts = key.split(".");
    for (var i = 0; i < parts.length; i++) {
      if (node == null || typeof node !== "object") return null;
      node = node[parts[i]];
    }
    return typeof node === "string" ? node : null;
  }

  // t("some.key", { count: 3 }) fills the {count} placeholder of the string.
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

  // "<key>One" for 1 (in French also for 0, so that text carries {count} too), "<key>Other"
  // otherwise. Languages with more forms, like Russian, use texts that fit every number
  // ("Загрузок: 3").
  function plural(key, count, vars) {
    var all = Object.assign({ count: count }, vars || {});
    var one = count === 1 || (count === 0 && META.language === "fr");
    return t(key + (one ? "One" : "Other"), all);
  }

  // "80%", or "80 %" where the language has a space there. The engine can write this too, but
  // it loads 2 to 4 MB for it and keeps them.
  function percent(value) {
    return Math.round(value) + (/^(fr|ru)$/.test(META.language) ? "\u00a0%" : "%");
  }

  // For a button that takes its row away: the second click of a double click would hit the next row,
  // which moved up. The keyboard has no `detail`.
  function single(run) {
    return function (e) {
      if (!(e.detail > 1)) run.call(this, e);
    };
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
      el.setAttribute("title", withKeys(label, el.dataset.keys));
      el.setAttribute("aria-label", label);
    });
  }

  // "Downloads (Ctrl+J)": a label with the keys of its command, when it has some.
  function withKeys(label, command) {
    var keys = META.keys && META.keys[command];
    return keys ? label + " (" + keys + ")" : label;
  }

  // Live locale switching without reloading the document.
  function setLocale(strings, meta) {
    if (strings && typeof strings === "object") {
      STRINGS = strings;
      window.MB_I18N = STRINGS;
    }
    if (meta && typeof meta === "object") {
      Object.assign(META, meta);
      window.MB_META = META;
    }
    if (document.documentElement) {
      document.documentElement.lang = META.language || "en";
    }
    applyI18n();
    if (typeof window.mbOnLocaleChange === "function") {
      window.mbOnLocaleChange(META.language || "en");
    }
  }

  function send(message) {
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(JSON.stringify(message));
    }
  }

  // For a page that saves every change at once. An answer that was already on its way when the
  // person made another change doesn't know it, and must not take it back.
  function saver() {
    var sent = 0;
    var answered = 0;
    return {
      send: function (config) { send({ cmd: "saveConfig", config: config, edit: ++sent }); },
      knowsAll: function (msg) {
        if (msg.edit) answered = msg.edit;
        return answered === sent;
      },
    };
  }

  var CUSTOM_THEME_VARS = [
    "color-scheme",
    "--bg-chrome",
    "--bg-page",
    "--bg-sidebar",
    "--bg-surface",
    "--bg-input",
    "--bg-card-inset",
    "--bg-elevated",
    "--bg-hover",
    "--bg-active",
    "--text-primary",
    "--text-secondary",
    "--text-tertiary",
    "--border-rgb",
    "--warning",
    "--danger",
    "--success",
  ];

  function hexToRgb(hex) {
    var m = /^#([0-9a-f]{6})$/i.exec(hex || "");
    if (!m) return null;
    var n = parseInt(m[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  function clampByte(n) {
    return Math.max(0, Math.min(255, Math.round(n)));
  }

  function rgbToHex(rgb) {
    return "#" + rgb.map(function (c) {
      var s = clampByte(c).toString(16);
      return s.length === 1 ? "0" + s : s;
    }).join("");
  }

  function mixRgb(a, b, t) {
    return [
      clampByte(a[0] + (b[0] - a[0]) * t),
      clampByte(a[1] + (b[1] - a[1]) * t),
      clampByte(a[2] + (b[2] - a[2]) * t),
    ];
  }

  // Matches src/config.rs perceived luminance polarity (Rec. 601).
  function isDarkRgb(rgb) {
    return 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2] < 140;
  }

  // WCAG 2.1 relative luminance.
  function luminance(rgb) {
    var lin = rgb.map(function (c) {
      c /= 255;
      return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
  }

  // WCAG 2.1 contrast ratio between two #rrggbb colours (returns 0 if invalid).
  function contrastRatio(hexA, hexB) {
    var a = hexToRgb(hexA);
    var b = hexToRgb(hexB);
    if (!a || !b) return 0;
    var la = luminance(a);
    var lb = luminance(b);
    return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
  }

  // Move `rgb` towards `target` until it reaches `min`:1 against every backdrop.
  function reachContrast(rgb, target, backdrops, min) {
    var hex = rgbToHex(rgb);
    for (var t = 0.04; t <= 1.001; t += 0.04) {
      var ok = backdrops.every(function (b) { return contrastRatio(hex, b) >= min; });
      if (ok) break;
      hex = rgbToHex(mixRgb(rgb, target, t));
    }
    return hex;
  }

  // Accent roles: readable text on surfaces, a solid fill, and text on that
  // fill. Mid-tone accents deepen slightly for white text; bright ones
  // (yellow, green) keep their colour and take dark text.
  function applyAccentRoles(root, rgb) {
    var cs = getComputedStyle(root);
    var read = function (name) { return cs.getPropertyValue(name).trim(); };
    var backdrops = ["--bg-page", "--bg-surface", "--bg-elevated"].map(read).filter(hexToRgb);
    var tinted = backdrops.map(function (b) { return rgbToHex(mixRgb(hexToRgb(b), rgb, 0.16)); });
    var primary = hexToRgb(read("--text-primary")) || [238, 241, 246];
    var bright = luminance(rgb) > 0.32;
    root.style.setProperty("--accent-text", reachContrast(rgb, primary, backdrops.concat(tinted), 4.5));
    root.style.setProperty("--accent-fill", bright ? rgbToHex(rgb) : reachContrast(rgb, [0, 0, 0], ["#ffffff"], 4.5));
    root.style.setProperty("--accent-contrast", bright ? "#0d0f12" : "#ffffff");
  }

  function clearCustomThemeVars(root) {
    for (var i = 0; i < CUSTOM_THEME_VARS.length; i++) {
      root.style.removeProperty(CUSTOM_THEME_VARS[i]);
    }
  }

  function applyCustomTheme(root, ct) {
    var baseHex = hexToRgb(ct.baseColor) ? ct.baseColor : "#0f1117";
    var surfHex = hexToRgb(ct.surfaceColor) ? ct.surfaceColor : "#181c26";
    var baseRgb = hexToRgb(baseHex);
    var surfRgb = hexToRgb(surfHex);
    var dark = isDarkRgb(baseRgb);
    var target = dark ? [255, 255, 255] : [0, 0, 0];

    // How far menus, hovered and chosen things stand out from the surface.
    var step = ct.contrast === "low" ? 0.55 : ct.contrast === "high" ? 1.8 : 1;
    var elevatedHex = dark
      ? rgbToHex(mixRgb(surfRgb, target, 0.04 * step))
      : rgbToHex(mixRgb(surfRgb, [255, 255, 255], Math.min(1, 0.5 * step)));
    var hoverHex = rgbToHex(mixRgb(surfRgb, target, (dark ? 0.07 : 0.06) * step));
    var activeHex = rgbToHex(mixRgb(surfRgb, target, (dark ? 0.13 : 0.11) * step));

    var textPrimary = dark ? "#eef1f6" : "#14171f";
    var textPrimaryRgb = hexToRgb(textPrimary);
    var secMix = dark ? 0.34 : 0.30;
    var textSecondary = rgbToHex(mixRgb(textPrimaryRgb, surfRgb, secMix));
    while (secMix > 0.08 && (contrastRatio(textSecondary, surfHex) < 4.5 || contrastRatio(textSecondary, baseHex) < 4.5)) {
      secMix -= 0.06;
      textSecondary = rgbToHex(mixRgb(textPrimaryRgb, surfRgb, Math.max(0, secMix)));
    }
    var textTertiary = reachContrast(
      mixRgb(textPrimaryRgb, surfRgb, dark ? 0.56 : 0.50),
      textPrimaryRgb,
      [baseHex, surfHex, elevatedHex],
      4.5
    );

    var borderRgb = dark ? "255, 255, 255" : "15, 23, 42";

    root.dataset.polarity = dark ? "dark" : "light";
    root.style.setProperty("color-scheme", dark ? "dark" : "light");
    root.style.setProperty("--bg-chrome", baseHex);
    root.style.setProperty("--bg-page", baseHex);
    root.style.setProperty("--bg-sidebar", rgbToHex(mixRgb(baseRgb, surfRgb, 0.25)));
    root.style.setProperty("--bg-surface", surfHex);
    root.style.setProperty("--bg-input", rgbToHex(mixRgb(baseRgb, surfRgb, 0.72)));
    root.style.setProperty("--bg-card-inset", rgbToHex(mixRgb(baseRgb, surfRgb, 0.45)));
    root.style.setProperty("--bg-elevated", elevatedHex);
    root.style.setProperty("--bg-hover", hoverHex);
    root.style.setProperty("--bg-active", activeHex);
    root.style.setProperty("--text-primary", textPrimary);
    root.style.setProperty("--text-secondary", textSecondary);
    root.style.setProperty("--text-tertiary", textTertiary);
    root.style.setProperty("--border-rgb", borderRgb); // tokens.css makes the lines from it
    root.style.setProperty("--warning", dark ? "#e8b45a" : "#8a5a12");
    root.style.setProperty("--danger", dark ? "#ff6b6b" : "#c63839");
    root.style.setProperty("--success", dark ? "#4cc38a" : "#1e7c51");
  }

  // What Settings and the welcome page offer. Each list is in the order of the cards.
  var THEMES = {
    dark: [
      "default-dark", "oled-black", "graphite", "midnight", "nord-dark", "catppuccin-mocha", "tokyo-night",
      "rose-pine", "warm-charcoal", "gruvbox-dark", "everforest-dark", "dracula", "high-contrast-dark",
    ],
    light: ["clean-light", "catppuccin-latte", "rose-pine-dawn", "solarized-light", "high-contrast-light"],
  };
  // The browser in small, in the colours that pages.css has for `data-theme-preview`.
  var THEME_PREVIEW = '<span class="tp-tabs"><span class="tp-tab"><i class="tp-accent"></i><i></i></span><i></i><i></i></span>' +
    '<span class="tp-body"><span class="tp-side"><i></i><i></i><i></i></span>' +
    '<span class="tp-page"><span class="tp-omni"></span><i></i><i class="tp-accent"></i></span></span>';
  var ACCENTS = {
    blue: "#5e8bff",
    violet: "#8b7bff",
    purple: "#c678dd",
    pink: "#ff6b8b",
    red: "#f0625f",
    orange: "#ff8a4c",
    amber: "#f5a524",
    green: "#4cc38a",
    teal: "#2ec4b6",
    gray: "#9aa4b2",
  };

  // Attributes of <html> that the style sheets read: the field of the settings, and its usual value.
  var LOOK = {
    corners: ["cornerStyle", "balanced"],
    density: ["density", "comfortable"],
    layout: ["layout", "standard"],
    tabStyle: ["tabStyle", "pills"],
    tabWidth: ["tabWidth", "dynamic"],
    tabOverflow: ["tabOverflow", "shrink"],
    closeBtn: ["closeButtonMode", "always"],
    sleepingTabs: ["sleepingTabs", "dimmed"],
    omniboxStyle: ["omniboxStyle", "full"],
    omniboxAlign: ["omniboxAlign", "left"],
    font: ["uiFont", "system"],
    uiScale: ["uiScale", 100],
    motion: ["motion", "smooth"],
    privateTint: ["privateTint", "violet"],
    energySaver: ["energySaverActive", false],
    sidebarHover: ["hoverExpandSidebar", false],
  };

  function setData(root, name, value) {
    if (root.dataset[name] !== value) root.dataset[name] = value;
  }

  function applyAppearance(a) {
    if (!a) return;
    var root = document.documentElement;
    Object.keys(LOOK).forEach(function (name) {
      var value = a[LOOK[name][0]];
      setData(root, name, String(value == null || value === "" ? LOOK[name][1] : value));
    });

    var theme = a.resolvedTheme || a.theme || "default-dark";
    var custom = theme === "custom" ? a.customTheme || {} : null;
    var borders = (custom && custom.borderIntensity) || a.borderIntensity || "subtle";
    setData(root, "borders", borders);
    var colors = JSON.stringify([theme, custom, borders, !!a.accentFromTheme, a.accentColor]);
    if (colors === lastColors) return;
    var wasCustom = root.dataset.theme === "custom";
    lastColors = colors;
    setData(root, "theme", theme);
    if (custom) applyCustomTheme(root, custom);
    else if (wasCustom) clearCustomThemeVars(root);
    var look = getComputedStyle(root);
    if (!custom) setData(root, "polarity", look.colorScheme.indexOf("light") === 0 ? "light" : "dark");

    var own = custom ? custom.accentColor : a.accentFromTheme ? look.getPropertyValue("--theme-accent").trim() : "";
    var accent = hexToRgb(own) ? own : a.accentColor;
    var rgb = hexToRgb(accent);
    if (!rgb) return;
    root.style.setProperty("--accent", accent);
    root.style.setProperty("--accent-rgb", rgb.join(", "));
    applyAccentRoles(root, rgb);
  }

  // The window of an installed site wears the colour that the site's manifest chose for its bar,
  // with text and highlights that still read on it. No colour (or one that is not hex) puts the
  // colours of the settings back.
  function applyAppTint(hex) {
    var root = document.documentElement;
    var names = ["--app-strip-bg", "--app-text", "--app-text-soft", "--app-hover", "--app-active"];
    var rgb = hexToRgb(hex);
    if (!rgb) {
      names.forEach(function (name) { root.style.removeProperty(name); });
      delete root.dataset.appTint;
      return;
    }
    var bg = rgbToHex(rgb);
    var light = [238, 241, 246];
    var dark = [20, 23, 31];
    // Of the two texts, the one that reads better wins: a colour in the middle cannot hide the bar.
    var isLight = contrastRatio(rgbToHex(light), bg) >= contrastRatio(rgbToHex(dark), bg);
    var text = isLight ? light : dark;
    var toward = isLight ? [255, 255, 255] : [0, 0, 0];
    var soft = reachContrast(mixRgb(text, rgb, isLight ? 0.34 : 0.30), text, [bg], 4.5);
    root.style.setProperty("--app-strip-bg", bg);
    root.style.setProperty("--app-text", rgbToHex(text));
    root.style.setProperty("--app-text-soft", soft);
    root.style.setProperty("--app-hover", rgbToHex(mixRgb(rgb, toward, isLight ? 0.10 : 0.08)));
    root.style.setProperty("--app-active", rgbToHex(mixRgb(rgb, toward, isLight ? 0.18 : 0.14)));
    root.dataset.appTint = "";
  }

  function syncRange(input) {
    if (!input || !input.style) return;
    var min = parseFloat(input.min);
    if (isNaN(min)) min = 0;
    var max = parseFloat(input.max);
    if (isNaN(max)) max = 100;
    var val = parseFloat(input.value);
    if (isNaN(val)) val = min;
    var pct = max > min ? ((val - min) / (max - min)) * 100 : 0;
    if (pct < 0) pct = 0;
    if (pct > 100) pct = 100;
    input.style.setProperty("--range-pct", pct.toFixed(2) + "%");
  }

  function initRanges(root) {
    root = root || document;
    root.querySelectorAll('input[type="range"]').forEach(function (el) {
      syncRange(el);
      if (!el._mbRangeBound) {
        el._mbRangeBound = true;
        el.addEventListener("input", function () { syncRange(el); });
        el.addEventListener("change", function () { syncRange(el); });
      }
    });
  }

  function onRangeEvent(e) {
    var target = e.target;
    if (target && target.tagName === "INPUT" && target.type === "range") {
      syncRange(target);
    }
  }

  document.addEventListener("input", onRangeEvent, { passive: true });
  document.addEventListener("change", onRangeEvent, { passive: true });
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", function () { initRanges(document); }, { once: true });
  } else {
    initRanges(document);
  }

  // The engine lays out all of a one-line field at once: a paste of 1 MB froze the page for more
  // than a second. These fields take FIELD_LIMIT characters unless they set their own `maxlength`,
  // and a longer paste is cut here, before the engine sees it: `maxlength` cuts it only at the end.
  var FIELD_LIMIT = 4096;
  var ONE_LINE = /^(text|search|url|email|password|tel)$/;

  function pasteLimit(el) {
    if (!el || (el.tagName !== "TEXTAREA" && !(el.tagName === "INPUT" && ONE_LINE.test(el.type)))) return 0;
    if (el.maxLength > 0) return el.maxLength;
    return el.tagName === "INPUT" ? FIELD_LIMIT : 0;
  }

  function cutText(text, limit) {
    if (text.length <= limit) return text;
    var last = text.charCodeAt(limit - 1);
    return text.slice(0, last >= 0xd800 && last < 0xdc00 ? limit - 1 : limit); // never half an emoji
  }

  // Rust keeps up to 8 KB of an unfinished text for each tab (`tabs::DRAFT_LIMIT`).
  function sendDraft(tab, field, text) {
    send({ cmd: "saveDraft", id: tab, field: field, text: text === null ? null : cutText(text, 8192) });
  }

  // WebView2 writes what is typed in a form to its files as plain text, and it takes our own pages for
  // websites: the address bar, the vault. `autocomplete="off"` doesn't stop it. A code for one use is
  // what no browser keeps.
  function keepToOurselves(el) {
    var isText = el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && ONE_LINE.test(el.type));
    if (isText && META.platform === "windows") el.setAttribute("autocomplete", "one-time-code");
  }

  document.addEventListener("focusin", function (e) {
    var limit = pasteLimit(e.target);
    if (limit && e.target.maxLength !== limit) e.target.maxLength = limit;
    keepToOurselves(e.target);
  });

  // An address copied from a document or a terminal can come in pieces, one on each line. The field
  // would put spaces between them, which makes a search of it. Rust joins them by the same rule
  // (`navigation::unbroken`).
  function joinAddress(text) {
    var pieces = text.split(/[\r\n\t]/).map(function (p) { return p.trim(); }).filter(Boolean);
    var joined = pieces.join("");
    var address = /^([a-z][a-z0-9+.-]*:\/\/|localhost\b|[^\s/?#]+\.[^\s/?#]{2,}([/?#]|$)|\d+\.\d+\.\d+\.\d+)/i;
    var one = !/\s/.test(joined) && address.test(pieces[0] || "") &&
      !pieces.slice(1).some(function (p) { return p.indexOf("://") !== -1; });
    return one ? joined : pieces.join(" ");
  }

  document.addEventListener("paste", function (e) {
    var limit = pasteLimit(e.target);
    var text = limit && e.clipboardData ? e.clipboardData.getData("text/plain") : "";
    var broken = "address" in e.target.dataset && /[\r\n\t]/.test(text.trim());
    if (!limit || (text.length <= limit && !broken)) return;
    e.preventDefault();
    if (broken) text = joinAddress(cutText(text, limit));
    text = cutText(text, limit);
    if (e.target.tagName === "INPUT") text = text.replace(/[\r\n]+/g, " ");
    document.execCommand("insertText", false, text); // keeps undo and the input event
  }, true);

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
  // loads them (https://scheme.host). A website can start with the same name.
  // The same rule as `split_internal` in protocol.rs.
  function isInternal(url) {
    if (typeof url !== "string" || !META.scheme) return false;
    var at;
    try { at = new URL(url); } catch (_) { return url.trim().toLowerCase().indexOf(META.scheme + ":") === 0; }
    if (at.protocol === META.scheme + ":") return true;
    var host = at.hostname.replace(/\.+$/, "");
    return /^https?:$/.test(at.protocol) && host.indexOf(META.scheme + ".") === 0 &&
      (META.hosts || []).indexOf(host.slice(META.scheme.length + 1)) !== -1;
  }

  // A link of the top bar or of the New Tab page, clicked as in any page: the middle button and Ctrl
  // give it a tab of its own.
  function openLink(e, url) {
    e.preventDefault();
    if (e.button === 1 || (IS_MAC ? e.metaKey : e.ctrlKey)) send({ cmd: "openLink", url: url, shift: e.shiftKey });
    else send({ cmd: "navigate", input: url });
  }

  // Read a file that the person chose. Every failure says so: Rust refuses larger ones too.
  var MAX_IMPORT_BYTES = 16 * 1024 * 1024;
  function readFile(file, onText, onError) {
    if (file.size > MAX_IMPORT_BYTES) {
      onError(t("settings.migration.importTooLarge"));
      return;
    }
    var reader = new FileReader();
    reader.onload = function () { onText(String(reader.result || "")); };
    reader.onerror = function () { onError(t("settings.migration.importUnreadable")); };
    reader.readAsText(file);
  }

  window.MB = {
    readFile: readFile,
    t: t,
    plural: plural,
    single: single,
    percent: percent,
    applyI18n: applyI18n,
    setLocale: setLocale,
    send: send,
    saver: saver,
    sendDraft: sendDraft,
    applyAppearance: applyAppearance,
    applyAppTint: applyAppTint,
    THEMES: THEMES,
    THEME_PREVIEW: THEME_PREVIEW,
    ACCENTS: ACCENTS,
    syncRange: syncRange,
    initRanges: initRanges,
    contrastRatio: contrastRatio,
    hostOf: hostOf,
    monogram: monogram,
    hueFor: hueFor,
    isInternal: isInternal,
    openLink: openLink,
    meta: META,
    isMac: IS_MAC,
    withKeys: withKeys,
  };
})();
