// First-run setup in 5 steps, with live theme and language changes.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var config = null;
  var step = 1;
  var TOTAL_STEPS = 5;
  var powerStatus = { hasBattery: false, onBattery: false, batteryPercent: null };
  var availableEnergyModes = ["off", "always"];

  var ENERGY_MODE_KEYS = {
    off: "settings.performance.energyOff",
    below20: "settings.performance.energyBelow20",
    onBattery: "settings.performance.energyOnBattery",
    always: "settings.performance.energyAlways",
  };

  var browsersScanned = false;
  var scanningBrowsers = false; // the question is on its way
  var saysScanning = false; // and it takes so long that the page says so
  var scanWait = MB.steady();
  var detectedBrowsers = [];
  var selectedBrowserId = "";
  var currentPreview = null;
  var previewWarning = "";
  var saysLoading = false;
  var previewWait = MB.steady();
  var importWait = MB.steady();
  var importing = false;
  var imported = false;
  var systemDark = true;

  var PRIVACY_KEYS = [
    "adBlocker",
    "resistFingerprinting",
    "blockWebgl",
    "blockWebgpu",
    "webrtcIpProtection",
    "webrtcRelayOnly",
    "blockHardwareSensors",
    "blockBeaconPing",
    "clipboardPermissionsGuard",
    "httpsOnly",
    "stripTrackingParams",
    "strictReferrer",
    "globalPrivacyControl",
    "doNotTrack",
    "blockThirdPartyCookies",
  ];

  var STANDARD_PRIVACY = {
    adBlocker: true,
    resistFingerprinting: false,
    blockWebgl: false,
    blockWebgpu: false,
    webrtcIpProtection: true,
    webrtcRelayOnly: false,
    blockHardwareSensors: false,
    blockBeaconPing: true,
    clipboardPermissionsGuard: false,
    httpsOnly: false,
    stripTrackingParams: true,
    strictReferrer: true,
    globalPrivacyControl: true,
    doNotTrack: false,
    blockThirdPartyCookies: true,
  };

  var STRICT_PRIVACY = {
    adBlocker: true,
    resistFingerprinting: true,
    blockWebgl: true,
    blockWebgpu: true,
    webrtcIpProtection: true,
    webrtcRelayOnly: true,
    blockHardwareSensors: true,
    blockBeaconPing: true,
    clipboardPermissionsGuard: true,
    httpsOnly: true,
    stripTrackingParams: true,
    strictReferrer: true,
    globalPrivacyControl: true,
    doNotTrack: true,
    blockThirdPartyCookies: true,
  };

  var saver = MB.saver();

  function saveConfig() {
    if (config) saver.send(config);
  }

  function ensureConfig(c) {
    if (!c) return;
    if (!c.appearance) c.appearance = {};
    if (!c.privacy) c.privacy = {};
    if (!c.adblock) c.adblock = { enabled: c.privacy.adBlocker !== false, tier: "standard" };
    if (!c.adblock.tier) c.adblock.tier = "standard";
    if (!c.downloads) c.downloads = { accelerated: true, accelConnections: "auto" };
    if (typeof c.downloads.accelerated !== "boolean") c.downloads.accelerated = true;
    if (!c.performance) c.performance = { memorySaver: true, sleepAfter: "15m" };
    if (!c.performance.energySaver) c.performance.energySaver = { mode: "off", showToolbarIndicator: true };
  }

  function setStep(next) {
    step = Math.max(1, Math.min(TOTAL_STEPS, next));
    for (var i = 1; i <= TOTAL_STEPS; i++) $("w-step-" + i).hidden = i !== step;
    $("welcome-scroll").scrollTop = 0;
    renderSteps();
    if (step === 4 && !browsersScanned) scanBrowsers();
    renderNavigation();
  }

  // While a browser waits to be imported, that is what the strong button does, and the way on says that
  // it leaves without it. During an import there is no way on: its answer would come to nobody.
  function renderNavigation() {
    var waits = step === 4 && !imported && !!selectedBrowser();
    var next = $("w-next");
    next.dataset.i18n = waits ? "welcome.nextWithout" : "welcome.next";
    next.textContent = MB.t(next.dataset.i18n);
    next.classList.toggle("primary", !waits);
    $("w-import-btn").classList.toggle("primary", waits);
    $("w-import-btn").disabled = importing || saysScanning || !selectedBrowser();
    $("welcome-skip").hidden = step === TOTAL_STEPS;
    $("w-back").hidden = step === 1;
    next.hidden = step === TOTAL_STEPS;
    $("w-finish").hidden = step !== TOTAL_STEPS;
    document.querySelectorAll(".welcome-footer button, #welcome-skip, #w-scan-browsers, [data-step-dot]").forEach(function (button) {
      button.disabled = importing || (button.id === "w-scan-browsers" && scanningBrowsers);
    });
  }

  function renderSteps() {
    $("welcome-dots").setAttribute("aria-label", MB.t("welcome.progress"));
    document.querySelectorAll("[data-step-dot]").forEach(function (dot) {
      var n = Number(dot.dataset.stepDot);
      dot.classList.toggle("done", n < step);
      if (n === step) dot.setAttribute("aria-current", "step");
      else dot.removeAttribute("aria-current");
      dot.title = MB.t("welcome.stepOf", { n: n, total: TOTAL_STEPS });
      dot.setAttribute("aria-label", dot.title);
    });
  }

  // ------------------------------------------------------------------
  // Step 1: Languages
  // ------------------------------------------------------------------

  function availableLanguages() {
    if (Array.isArray(MB.meta.languages) && MB.meta.languages.length) {
      return MB.meta.languages;
    }
    return [
      { code: "en", name: "English" },
      { code: "pt-BR", name: "Português (Brasil)" },
      { code: "fr", name: "Français" },
      { code: "ru", name: "Русский" },
      { code: "tr", name: "Türkçe" },
      { code: "hi", name: "हिन्दी" },
    ];
  }

  var SVG_NS = "http://www.w3.org/2000/svg";

  function svgEl(tag, attrs) {
    var el = document.createElementNS(SVG_NS, tag);
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        el.setAttribute(k, String(attrs[k]));
      });
    }
    return el;
  }

  function createFlagSvg(code) {
    var svg = svgEl("svg", {
      class: "welcome-flag",
      viewBox: "0 0 20 14",
      width: 20,
      height: 14,
      "aria-hidden": "true",
    });

    if (code === "en") {
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 20, height: 14, rx: 2, fill: "#f4f6fa" }));
      for (var s = 0; s < 7; s++) {
        svg.appendChild(svgEl("rect", { x: 0, y: s * 2, width: 20, height: 1.05, fill: "#d63b47" }));
      }
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 9, height: 7.5, fill: "#1f3c88" }));
      var stars = [
        [2, 2], [4.5, 2], [7, 2],
        [3.2, 3.8], [5.8, 3.8],
        [2, 5.6], [4.5, 5.6], [7, 5.6],
      ];
      stars.forEach(function (pt) {
        svg.appendChild(svgEl("circle", { cx: pt[0], cy: pt[1], r: 0.52, fill: "#ffffff" }));
      });
      return svg;
    }

    if (code === "pt-BR") {
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 20, height: 14, rx: 2, fill: "#1b9e4b" }));
      svg.appendChild(svgEl("polygon", { points: "10,2 18,7 10,12 2,7", fill: "#facc15" }));
      svg.appendChild(svgEl("circle", { cx: 10, cy: 7, r: 2.9, fill: "#1d4ed8" }));
      svg.appendChild(svgEl("path", {
        d: "M7.4 6.5c1.7-.7 3.7-.5 5.2.6",
        fill: "none",
        stroke: "#ffffff",
        "stroke-width": "0.85",
        "stroke-linecap": "round",
      }));
      return svg;
    }

    if (code === "tr") {
      svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 20, height: 14, rx: 2, fill: "#d63b47" }));
      // The crescent is a white circle with a red one over it.
      svg.appendChild(svgEl("circle", { cx: 7.6, cy: 7, r: 3.6, fill: "#f4f6fa" }));
      svg.appendChild(svgEl("circle", { cx: 8.6, cy: 7, r: 2.9, fill: "#d63b47" }));
      svg.appendChild(svgEl("polygon", {
        points: "10.6,7 12.28,6.45 12.28,4.69 13.31,6.12 14.99,5.57 13.95,7 14.99,8.43 13.31,7.88 12.28,9.31 12.28,7.55",
        fill: "#f4f6fa",
      }));
      return svg;
    }

    // Three bands: [x, y, width, height, colour]. The CSS rounds the corners.
    var bands = {
      fr: [[0, 0, 7, 14, "#27408b"], [6.67, 0, 6.66, 14, "#f4f6fa"], [13.33, 0, 6.67, 14, "#d63b47"]],
      ru: [[0, 0, 20, 4.67, "#f4f6fa"], [0, 4.67, 20, 4.66, "#2a55b0"], [0, 9.33, 20, 4.67, "#d63b47"]],
      hi: [[0, 0, 20, 4.67, "#f08a2e"], [0, 4.67, 20, 4.66, "#f4f6fa"], [0, 9.33, 20, 4.67, "#1b8a3e"]],
    }[code];
    if (bands) {
      bands.forEach(function (b) {
        svg.appendChild(svgEl("rect", { x: b[0], y: b[1], width: b[2], height: b[3], fill: b[4] }));
      });
      // The wheel in the middle of the Indian flag.
      if (code === "hi") {
        svg.appendChild(svgEl("circle", { cx: 10, cy: 7, r: 1.7, fill: "none", stroke: "#1f3c88", "stroke-width": "0.7" }));
        svg.appendChild(svgEl("circle", { cx: 10, cy: 7, r: 0.45, fill: "#1f3c88" }));
      }
      return svg;
    }

    svg.appendChild(svgEl("rect", { x: 0, y: 0, width: 20, height: 14, rx: 2, fill: "#242b38" }));
    svg.appendChild(svgEl("circle", { cx: 10, cy: 7, r: 4.2, fill: "none", stroke: "#8b94a5", "stroke-width": "1.1" }));
    svg.appendChild(svgEl("path", { d: "M6 7h8M10 2.8v8.4", fill: "none", stroke: "#8b94a5", "stroke-width": "1" }));
    return svg;
  }

  function createCheckSvg() {
    var svg = svgEl("svg", {
      class: "choice-check",
      viewBox: "0 0 16 16",
      width: 16,
      height: 16,
      "aria-hidden": "true",
    });
    svg.appendChild(svgEl("path", {
      d: "M3.2 8.4 6.5 11.7 12.8 4.6",
      fill: "none",
      stroke: "currentColor",
      "stroke-width": "1.5",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
    }));
    return svg;
  }

  function renderLanguages() {
    var grid = $("w-lang-grid");
    grid.textContent = "";
    var current = (config && config.language) || MB.meta.language || "en";
    availableLanguages().forEach(function (item) {
      var btn = document.createElement("button");
      btn.type = "button";
      var on = item.code === current;
      btn.className = "choice choice-lang" + (on ? " selected" : "");
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", on ? "true" : "false");

      var main = document.createElement("span");
      main.className = "choice-lang-main";
      main.appendChild(createFlagSvg(item.code));

      var title = document.createElement("span");
      title.className = "choice-title";
      title.textContent = item.name;
      main.appendChild(title);

      btn.appendChild(main);
      btn.appendChild(createCheckSvg());

      btn.addEventListener("click", function () {
        if (!config) return;
        config.language = item.code;
        saveConfig();
        renderLanguages();
      });
      grid.appendChild(btn);
    });
  }

  // ------------------------------------------------------------------
  // Step 2: Themes, Accents & Layout
  // ------------------------------------------------------------------

  // The theme on the screen, as `Appearance::resolved_theme` in Rust says it.
  function shownFamily() {
    var mode = config.appearance.colorMode;
    return mode === "light" || (mode === "system" && !systemDark) ? "light" : "dark";
  }

  function applyLook() {
    var a = config.appearance;
    MB.applyAppearance(Object.assign({}, a, { resolvedTheme: shownFamily() === "light" ? a.lightTheme : a.theme }));
  }

  function changeLook(change) {
    if (!config) return;
    Object.assign(config.appearance, change);
    applyLook();
    renderAppearance();
    saveConfig();
  }

  // Each family has its own theme, so going back and forth keeps both choices.
  var FAMILIES = { dark: "theme", light: "lightTheme" };

  function buildThemeGrids() {
    Object.keys(FAMILIES).forEach(function (family) {
      var grid = $("w-themes-" + family);
      MB.THEMES[family].forEach(function (id) {
        var card = document.createElement("button");
        card.type = "button";
        card.className = "theme-card";
        card.dataset.themeId = id;
        card.setAttribute("role", "radio");
        card.innerHTML = '<span class="theme-preview" data-theme-preview="' + id + '" aria-hidden="true">' + MB.THEME_PREVIEW +
          '</span><span class="theme-name" data-i18n="settings.appearance.themes.' + id + '"></span>';
        card.addEventListener("click", function () {
          var change = {};
          change[FAMILIES[family]] = id;
          changeLook(change);
        });
        grid.appendChild(card);
      });
      MB.applyI18n(grid);
    });
  }

  document.querySelectorAll('input[name="w-mode"]').forEach(function (el) {
    el.addEventListener("change", function () { if (el.checked) changeLook({ colorMode: el.value }); });
  });
  $("w-follow").addEventListener("change", function () {
    changeLook({ colorMode: this.checked ? "system" : systemDark ? "dark" : "light" });
  });

  function buildSwatches() {
    var box = $("w-swatches");
    box.textContent = "";
    Object.keys(MB.ACCENTS).forEach(function (name) {
      var color = MB.ACCENTS[name];
      var b = document.createElement("button");
      b.type = "button";
      b.className = "swatch";
      b.dataset.color = color;
      b.style.setProperty("--c", color);
      b.setAttribute("data-i18n-title", "settings.appearance.accents." + name);
      b.title = MB.t(b.dataset.i18nTitle);
      b.setAttribute("aria-label", b.title);
      b.addEventListener("click", function () {
        if (!config) return;
        config.appearance.accentColor = color;
        config.appearance.accentFromTheme = false;
        applyLook();
        renderAppearance();
        saveConfig();
      });
      box.appendChild(b);
    });
  }

  document.querySelectorAll('input[name="w-layout"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
      config.appearance.layout = el.value;
      applyLook();
      saveConfig();
    });
  });

  function renderAppearance() {
    var look = (config && config.appearance) || {};
    var shown = config ? shownFamily() : "dark";
    var accent = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim().toLowerCase();
    var layout = look.layout || "standard";

    document.querySelectorAll('input[name="w-mode"]').forEach(function (el) { el.checked = el.value === shown; });
    $("w-follow").checked = look.colorMode === "system";
    Object.keys(FAMILIES).forEach(function (family) {
      var grid = $("w-themes-" + family);
      grid.hidden = family !== shown;
      grid.querySelectorAll(".theme-card").forEach(function (card) {
        var on = card.dataset.themeId === (look[FAMILIES[family]] || (family === "dark" ? "default-dark" : "clean-light"));
        card.classList.toggle("selected", on);
        card.setAttribute("aria-checked", String(on));
      });
    });
    document.querySelectorAll("#w-swatches .swatch").forEach(function (sw) {
      sw.classList.toggle("selected", sw.dataset.color === accent);
    });
    document.querySelectorAll('input[name="w-layout"]').forEach(function (el) {
      el.checked = el.value === layout;
    });
  }

  // ------------------------------------------------------------------
  // Step 3: Privacy & Performance
  // ------------------------------------------------------------------

  function applyPrivacyProfile(preset, name) {
    if (!config) return;
    PRIVACY_KEYS.forEach(function (k) { config.privacy[k] = preset[k]; });
    config.privacy.profile = name;
    config.adblock.enabled = !!preset.adBlocker;
    renderPrivacyAndPerf();
    saveConfig();
  }

  $("w-priv-standard").addEventListener("click", function () {
    applyPrivacyProfile(STANDARD_PRIVACY, "standard");
  });
  $("w-priv-strict").addEventListener("click", function () {
    applyPrivacyProfile(STRICT_PRIVACY, "strict");
  });
  $("w-adblock").addEventListener("change", function (e) {
    if (!config) return;
    var on = !!e.target.checked;
    config.adblock.enabled = on;
    config.privacy.adBlocker = on;
    renderPrivacyAndPerf();
    saveConfig();
  });
  $("w-adblock-tier").addEventListener("change", function (e) {
    if (!config) return;
    config.adblock.tier = e.target.value;
    saveConfig();
  });
  $("w-dl-accel").addEventListener("change", function (e) {
    if (!config) return;
    config.downloads.accelerated = !!e.target.checked;
    saveConfig();
  });
  $("w-sleep-after").addEventListener("change", function (e) {
    if (!config) return;
    var val = e.target.value;
    config.performance.sleepAfter = val;
    config.performance.memorySaver = val !== "never";
    saveConfig();
  });
  $("w-energy-mode").addEventListener("change", function (e) {
    if (!config) return;
    config.performance.energySaver.mode = e.target.value || "off";
    saveConfig();
  });

  function renderEnergyOptions() {
    var sel = $("w-energy-mode");
    var modes = (powerStatus && powerStatus.hasBattery)
      ? (Array.isArray(availableEnergyModes) && availableEnergyModes.length ? availableEnergyModes : ["off", "below20", "onBattery", "always"])
      : ["off", "always"];
    var current = (config && config.performance && config.performance.energySaver && config.performance.energySaver.mode) || "off";
    if (modes.indexOf(current) === -1) current = "off";
    sel.textContent = "";
    modes.forEach(function (mode) {
      var opt = document.createElement("option");
      opt.value = mode;
      opt.textContent = MB.t(ENERGY_MODE_KEYS[mode] || "settings.performance.energyOff");
      sel.appendChild(opt);
    });
    sel.value = current;
  }

  function renderPrivacyAndPerf() {
    renderEnergyOptions();
    if (!config) return;
    var isStrict = config.privacy.profile === "strict";
    $("w-priv-standard").classList.toggle("selected", !isStrict);
    $("w-priv-standard").setAttribute("aria-checked", !isStrict ? "true" : "false");
    $("w-priv-strict").classList.toggle("selected", isStrict);
    $("w-priv-strict").setAttribute("aria-checked", isStrict ? "true" : "false");
    var adblockOn = config.adblock.enabled !== false;
    $("w-adblock").checked = adblockOn;
    var tier = config.adblock.tier || "standard";
    $("w-adblock-tier-wrap").classList.toggle("is-disabled", !adblockOn);
    document.querySelectorAll('input[name="w-tier"]').forEach(function (el) {
      el.checked = el.value === tier;
      el.disabled = !adblockOn;
    });
    $("w-dl-accel").checked = config.downloads.accelerated !== false;
    var sa = config.performance.memorySaver === false ? "never" : (config.performance.sleepAfter || "15m");
    $("w-sleep-after").value = sa === "10m" ? "15m" : sa;
  }

  // ------------------------------------------------------------------
  // Step 4: Browser Import
  // ------------------------------------------------------------------

  function selectedBrowser() {
    for (var i = 0; i < detectedBrowsers.length; i++) {
      if (detectedBrowsers[i].id === selectedBrowserId) return detectedBrowsers[i];
    }
    return null;
  }

  function scanBrowsers() {
    if (scanningBrowsers) return;
    scanningBrowsers = true;
    scanWait.wait(function () {
      saysScanning = true;
      renderBrowsers();
    });
    MB.send({ cmd: "detectBrowsers" });
  }

  function requestPreview() {
    var b = selectedBrowser();
    if (!b) return;
    previewWait.wait(function () {
      saysLoading = true;
      currentPreview = null;
      renderPreview();
    });
    MB.send({ cmd: "previewBrowser", browserId: b.id, historyRange: "days90" });
  }

  function setHint(text) {
    $("w-browsers-hint").textContent = text || "";
  }

  function number(n) {
    return (n || 0).toLocaleString(MB.meta.language || "en");
  }

  function renderPreview() {
    var p = currentPreview;
    // The rows are there before their numbers, which then move nothing.
    $("w-preview-grid").hidden = !selectedBrowser();
    if (saysScanning || !selectedBrowser()) return;
    setHint(saysLoading ? MB.t("settings.migration.previewLoading") : p && previewWarning);
    $("w-count-bookmarks").textContent = p ? number(p.bookmarksCount) : "";
    $("w-count-folders").textContent = p ? number(p.foldersCount) : "";
    $("w-count-history").textContent = p ? number(p.historyCount) : "";
    $("w-count-tabs").textContent = p ? number(p.tabsCount) : "";
  }

  function renderBrowsers() {
    var cards = $("w-browser-cards");
    cards.textContent = "";
    if (detectedBrowsers.length && !selectedBrowser()) selectedBrowserId = detectedBrowsers[0].id;
    renderNavigation();
    $("w-step-4").classList.toggle("waits", !browsersScanned);
    cards.hidden = !detectedBrowsers.length;
    renderPreview();
    if (saysScanning) setHint(MB.t("settings.migration.detecting"));
    else if (cards.hidden) setHint(browsersScanned ? MB.t("settings.migration.noBrowsers") : "");

    detectedBrowsers.forEach(function (b) {
      var card = document.createElement("button");
      card.type = "button";
      var isSel = b.id === selectedBrowserId;
      card.className = "browser-card" + (isSel ? " selected" : "");
      card.setAttribute("role", "radio");
      card.setAttribute("aria-checked", isSel ? "true" : "false");

      var badge = document.createElement("span");
      badge.className = "browser-badge";
      badge.textContent = (b.name || "?").trim().charAt(0).toUpperCase();

      var meta = document.createElement("span");
      meta.className = "browser-meta";
      var name = document.createElement("span");
      name.className = "browser-name";
      name.textContent = b.name || b.id;
      var prof = document.createElement("span");
      prof.className = "browser-profile";
      prof.textContent = b.profileName || "";
      meta.appendChild(name);
      if (b.profileName) meta.appendChild(prof);

      card.appendChild(badge);
      card.appendChild(meta);
      card.addEventListener("click", function () {
        if (importing) return;
        selectedBrowserId = b.id;
        imported = false;
        $("w-import-status").hidden = true;
        renderBrowsers();
        requestPreview();
        cards.querySelector(".selected").focus();
      });
      cards.appendChild(card);
    });
  }

  $("w-scan-browsers").addEventListener("click", scanBrowsers);

  $("w-import-btn").addEventListener("click", function () {
    var b = selectedBrowser();
    if (!b || importing) return;
    importing = true;
    renderNavigation();
    $("w-import-progress-bar").style.transform = "scaleX(0.05)";
    importWait.wait(function () {
      $("w-import-status").hidden = true;
      $("w-import-progress").hidden = false;
    });
    MB.send({
      cmd: "importFromBrowser",
      browserId: b.id,
      bookmarks: true,
      preserveFolders: true,
      history: true,
      historyRange: "days90",
      quickLinks: true,
      searchEngines: true,
      tabs: true,
      duplicatePolicy: "skip",
    });
  });

  // ------------------------------------------------------------------
  // Navigation & Actions
  // ------------------------------------------------------------------

  document.querySelectorAll("[data-step-dot]").forEach(function (dot) {
    dot.addEventListener("click", function () {
      setStep(Number(dot.dataset.stepDot));
    });
  });

  $("w-back").addEventListener("click", function () { setStep(step - 1); });
  $("w-next").addEventListener("click", function () { setStep(step + 1); });
  $("welcome-skip").addEventListener("click", function () { MB.send({ cmd: "completeOnboarding" }); });
  $("w-finish").addEventListener("click", function () { MB.send({ cmd: "completeOnboarding" }); });
  var defaultBrowser = MB.defaultBrowser($("default-browser-state"), $("default-browser"));

  // ------------------------------------------------------------------
  // Locale & IPC
  // ------------------------------------------------------------------

  function renderAllText() {
    document.title = MB.t("welcome.title");
    renderSteps();
    renderLanguages();
    renderAppearance();
    renderPrivacyAndPerf();
    renderBrowsers();
    renderPreview();
  }

  window.mbOnLocaleChange = renderAllText;

  function showImported(msg) {
    importing = false;
    imported = msg.ok === true;
    renderNavigation();
    // The button that was pressed had been off meanwhile.
    if (document.activeElement === document.body) $(imported ? "w-next" : "w-import-btn").focus();
    $("w-import-progress").hidden = true;
    var status = $("w-import-status");
    status.hidden = false;
    if (msg.ok !== true) {
      status.textContent = MB.t("settings.migration.importFailed", { error: msg.error || "" });
    } else {
      status.textContent = MB.t("settings.migration.importDone", {
        bookmarks: number(msg.bookmarksImported != null ? msg.bookmarksImported : msg.bookmarksAdded),
        history: number(msg.historyImported != null ? msg.historyImported : msg.historyAdded),
        links: number(msg.quickLinksAdded),
      });
      if (msg.bookmarksSkipped) status.textContent += " " + MB.t("settings.migration.duplicatesSkipped") + ": " + number(msg.bookmarksSkipped) + ".";
      if (msg.workspace) status.textContent += " " + MB.t("settings.migration.tabsIn", { name: msg.workspace });
      if (msg.warning) status.textContent += " " + msg.warning;
    }
  }

  window.mbReceive = function (msg) {
    if (!msg) return;

    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }

    if (msg.type === "browsers") {
      scanWait.done(function () {
        scanningBrowsers = saysScanning = false;
        browsersScanned = true;
        detectedBrowsers = Array.isArray(msg.browsers) ? msg.browsers : [];
        renderBrowsers();
        if (detectedBrowsers.length && (!currentPreview || currentPreview.browserId !== selectedBrowserId)) {
          requestPreview();
        }
      });
      return;
    }

    if (msg.type === "browserPreview") {
      // The answer about the browser chosen before can come last.
      if (msg.preview.browserId !== selectedBrowserId) return;
      previewWait.done(function () {
        saysLoading = false;
        currentPreview = msg.preview;
        previewWarning = msg.warning || "";
        renderPreview();
      });
      return;
    }

    if (msg.type === "defaultBrowser") {
      defaultBrowser.receive(msg);
      return;
    }

    if (msg.type === "importProgress") {
      var pct = Math.max(0, Math.min(100, Number(msg.percent) || 0));
      $("w-import-progress-bar").style.transform = "scaleX(" + (pct / 100) + ")";
      return;
    }

    if (msg.type === "importResult" || msg.type === "importFailed") {
      importWait.done(function () { showImported(msg); });
      return;
    }

    if (msg.type === "powerStatus") {
      if (msg.status) powerStatus = msg.status;
      if (Array.isArray(msg.availableModes)) availableEnergyModes = msg.availableModes;
      renderEnergyOptions();
      return;
    }

    if (msg.type !== "state") return;

    var knowsAll = saver.knowsAll(msg);
    if (!config || knowsAll) config = msg.config;
    ensureConfig(config);
    if (msg.powerStatus) powerStatus = msg.powerStatus;
    if (Array.isArray(msg.availableEnergyModes)) availableEnergyModes = msg.availableEnergyModes;
    if (msg.appearance) systemDark = msg.appearance.systemDark !== false;
    // An older answer must not bring back what was changed meanwhile.
    if (knowsAll) MB.applyAppearance(msg.appearance || config.appearance);
    else applyLook();
    renderAllText();
  };

  MB.applyI18n();
  document.title = MB.t("welcome.title");
  buildThemeGrids();
  buildSwatches();
  renderLanguages();
  renderAppearance();
  setStep(1);
  MB.send({ cmd: "getState" });
})();
