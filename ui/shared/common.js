// Small helpers shared by the top bar and internal pages: translations,
// the IPC bridge and appearance (theme, accent colour, corners, density).
(function () {
  "use strict";

  var STRINGS = window.MB_I18N || {};
  var META = window.MB_META || {};
  var IS_MAC = /Mac/.test(navigator.platform || "");
  var lastAppearance = null;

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
    "--border-subtle",
    "--border-strong",
    "--warning",
    "--danger",
    "--success",
    "--accent-soft",
    "--private-chrome",
    "--private-tint",
    "--private-bg",
    "--private-border",
    "--scrim",
    "--shadow-panel",
    "--shadow-card",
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
    delete root.dataset.polarity;
  }

  function applyCustomTheme(root, ct, borderMode) {
    var baseHex = hexToRgb(ct.baseColor) ? ct.baseColor : "#0f1117";
    var surfHex = hexToRgb(ct.surfaceColor) ? ct.surfaceColor : "#181c26";
    var baseRgb = hexToRgb(baseHex);
    var surfRgb = hexToRgb(surfHex);
    var dark = isDarkRgb(baseRgb);
    var target = dark ? [255, 255, 255] : [0, 0, 0];

    var elevatedHex = dark
      ? rgbToHex(mixRgb(surfRgb, target, 0.04))
      : rgbToHex(mixRgb(surfRgb, [255, 255, 255], 0.5));
    var hoverHex = rgbToHex(mixRgb(surfRgb, target, dark ? 0.07 : 0.06));
    var activeHex = rgbToHex(mixRgb(surfRgb, target, dark ? 0.13 : 0.11));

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
    var subtleAlpha = dark ? 0.08 : 0.09;
    var strongAlpha = dark ? 0.15 : 0.18;
    if (borderMode === "crisp") {
      subtleAlpha = dark ? 0.17 : 0.18;
      strongAlpha = dark ? 0.30 : 0.32;
    }
    var borderSubtle = borderMode === "none" ? "transparent" : "rgba(" + borderRgb + ", " + subtleAlpha + ")";
    var borderStrong = borderMode === "none" ? "transparent" : "rgba(" + borderRgb + ", " + strongAlpha + ")";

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
    root.style.setProperty("--border-rgb", borderRgb);
    root.style.setProperty("--border-subtle", borderSubtle);
    root.style.setProperty("--border-strong", borderStrong);

    if (dark) {
      root.style.setProperty("--warning", "#e8b45a");
      root.style.setProperty("--danger", "#ff6b6b");
      root.style.setProperty("--success", "#4cc38a");
      root.style.setProperty("--accent-soft", "rgba(var(--accent-rgb), 0.16)");
      root.style.setProperty("--private-chrome", "#13111c");
      root.style.setProperty("--private-tint", "#9d7bff");
      root.style.setProperty("--private-bg", "rgba(157, 123, 255, 0.14)");
      root.style.setProperty("--private-border", "rgba(157, 123, 255, 0.34)");
      root.style.setProperty("--scrim", "rgba(0, 0, 0, 0.56)");
      root.style.setProperty("--shadow-panel", "0 0 0 1px var(--border-strong), 0 4px 10px rgba(0, 0, 0, 0.28)");
      root.style.setProperty("--shadow-card", "0 8px 24px rgba(0, 0, 0, 0.32)");
    } else {
      root.style.setProperty("--warning", "#b7791f");
      root.style.setProperty("--danger", "#d63b3b");
      root.style.setProperty("--success", "#1f8a58");
      root.style.setProperty("--accent-soft", "rgba(var(--accent-rgb), 0.14)");
      root.style.setProperty("--private-chrome", "#efecf8");
      root.style.setProperty("--private-tint", "#6c47d9");
      root.style.setProperty("--private-bg", "rgba(108, 71, 217, 0.12)");
      root.style.setProperty("--private-border", "rgba(108, 71, 217, 0.3)");
      root.style.setProperty("--scrim", "rgba(15, 23, 42, 0.42)");
      root.style.setProperty("--shadow-panel", "0 0 0 1px var(--border-strong), 0 2px 8px rgba(15, 23, 42, 0.08)");
      root.style.setProperty("--shadow-card", "0 8px 24px rgba(15, 23, 42, 0.10)");
    }
  }

  function applyAppearance(a) {
    if (!a) return;
    var theme = (typeof a.resolvedTheme === "string" && a.resolvedTheme)
      ? a.resolvedTheme
      : (a.theme || "default-dark");
    var ct = a.customTheme && typeof a.customTheme === "object" ? a.customTheme : {};
    var rawAccent = typeof a.accentColor === "string" ? a.accentColor : "";
    var accent = theme === "custom" && hexToRgb(ct.accentColor) ? ct.accentColor : rawAccent;
    var corners = a.cornerStyle || "balanced";
    var borders = theme === "custom" ? (ct.borderIntensity || a.borderIntensity || "subtle") : (a.borderIntensity || "subtle");
    var density = a.density || "comfortable";
    var layout = a.layout || "standard";
    var tabStyle = a.tabStyle || "pills";
    var tabWidth = a.tabWidth || "dynamic";
    var closeBtn = a.closeButtonMode || "always";
    var omniboxStyle = a.omniboxStyle || "full";
    var omniboxAlign = a.omniboxAlign || "left";
    var uiFont = a.uiFont || "system";
    var uiScale = String(a.uiScale || 100);
    var motion = a.motion || "smooth";
    var energySaver = a.energySaverActive ? "true" : "false";
    var tabOverflow = a.tabOverflow || "shrink";
    var sidebarHover = a.hoverExpandSidebar ? "true" : "false";
    var customKey = theme === "custom"
      ? [ct.baseColor || "", ct.surfaceColor || "", ct.accentColor || "", ct.borderIntensity || ""].join("|")
      : "";

    if (
      lastAppearance &&
      lastAppearance.accentColor === accent &&
      lastAppearance.theme === theme &&
      lastAppearance.customKey === customKey &&
      lastAppearance.cornerStyle === corners &&
      lastAppearance.borderIntensity === borders &&
      lastAppearance.density === density &&
      lastAppearance.layout === layout &&
      lastAppearance.tabStyle === tabStyle &&
      lastAppearance.tabWidth === tabWidth &&
      lastAppearance.closeButtonMode === closeBtn &&
      lastAppearance.omniboxStyle === omniboxStyle &&
      lastAppearance.omniboxAlign === omniboxAlign &&
      lastAppearance.uiFont === uiFont &&
      lastAppearance.uiScale === uiScale &&
      lastAppearance.motion === motion &&
      lastAppearance.energySaver === energySaver &&
      lastAppearance.tabOverflow === tabOverflow &&
      lastAppearance.sidebarHover === sidebarHover
    ) {
      return;
    }

    var root = document.documentElement;
    if (!lastAppearance || lastAppearance.accentColor !== accent) {
      var rgb = hexToRgb(accent);
      if (rgb) {
        root.style.setProperty("--accent", accent);
        root.style.setProperty("--accent-rgb", rgb.join(", "));
      }
    }
    if (!lastAppearance || lastAppearance.theme !== theme || lastAppearance.customKey !== customKey || (theme === "custom" && lastAppearance.borderIntensity !== borders)) {
      root.dataset.theme = theme;
      if (theme === "custom") {
        applyCustomTheme(root, ct, borders);
      } else if (!lastAppearance || lastAppearance.theme === "custom") {
        clearCustomThemeVars(root);
      }
    }
    if (!lastAppearance || lastAppearance.accentColor !== accent || lastAppearance.theme !== theme || lastAppearance.customKey !== customKey) {
      var accentRgb = hexToRgb(accent);
      if (accentRgb) applyAccentRoles(root, accentRgb);
    }
    if (!lastAppearance || lastAppearance.cornerStyle !== corners) {
      root.dataset.corners = corners;
    }
    if (!lastAppearance || lastAppearance.borderIntensity !== borders) {
      root.dataset.borders = borders;
    }
    if (!lastAppearance || lastAppearance.density !== density) {
      root.dataset.density = density;
    }
    if (!lastAppearance || lastAppearance.layout !== layout) {
      root.dataset.layout = layout;
    }
    if (!lastAppearance || lastAppearance.tabStyle !== tabStyle) {
      root.dataset.tabStyle = tabStyle;
    }
    if (!lastAppearance || lastAppearance.tabWidth !== tabWidth) {
      root.dataset.tabWidth = tabWidth;
    }
    if (!lastAppearance || lastAppearance.closeButtonMode !== closeBtn) {
      root.dataset.closeBtn = closeBtn;
    }
    if (!lastAppearance || lastAppearance.omniboxStyle !== omniboxStyle) {
      root.dataset.omniboxStyle = omniboxStyle;
    }
    if (!lastAppearance || lastAppearance.omniboxAlign !== omniboxAlign) {
      root.dataset.omniboxAlign = omniboxAlign;
    }
    if (!lastAppearance || lastAppearance.uiFont !== uiFont) {
      root.dataset.font = uiFont;
    }
    if (!lastAppearance || lastAppearance.uiScale !== uiScale) {
      root.dataset.uiScale = uiScale;
    }
    if (!lastAppearance || lastAppearance.motion !== motion) {
      root.dataset.motion = motion;
    }
    if (!lastAppearance || lastAppearance.energySaver !== energySaver) {
      root.dataset.energySaver = energySaver;
    }
    if (!lastAppearance || lastAppearance.tabOverflow !== tabOverflow) {
      root.dataset.tabOverflow = tabOverflow;
    }
    if (!lastAppearance || lastAppearance.sidebarHover !== sidebarHover) {
      root.dataset.sidebarHover = sidebarHover;
    }

    lastAppearance = {
      accentColor: accent,
      theme: theme,
      customKey: customKey,
      cornerStyle: corners,
      borderIntensity: borders,
      density: density,
      layout: layout,
      tabStyle: tabStyle,
      tabWidth: tabWidth,
      closeButtonMode: closeBtn,
      omniboxStyle: omniboxStyle,
      omniboxAlign: omniboxAlign,
      uiFont: uiFont,
      uiScale: uiScale,
      motion: motion,
      energySaver: energySaver,
      tabOverflow: tabOverflow,
      sidebarHover: sidebarHover,
    };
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

  document.addEventListener("focusin", function (e) {
    var limit = pasteLimit(e.target);
    if (limit && e.target.maxLength !== limit) e.target.maxLength = limit;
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
  function isInternal(url) {
    if (typeof url !== "string" || !META.scheme) return false;
    var lower = url.toLowerCase();
    if (lower.indexOf(META.scheme + "://") === 0) return true;
    var web = /^https?:\/\/([^\/?#]*)/.exec(lower);
    return !!web && web[1].indexOf(META.scheme + ".") === 0 &&
      (META.hosts || []).indexOf(web[1].slice(META.scheme.length + 1)) !== -1;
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
    percent: percent,
    applyI18n: applyI18n,
    setLocale: setLocale,
    send: send,
    sendDraft: sendDraft,
    applyAppearance: applyAppearance,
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
  };
})();
