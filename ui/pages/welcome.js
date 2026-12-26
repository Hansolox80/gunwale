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
  var scanningBrowsers = false;
  var detectedBrowsers = [];
  var selectedBrowserId = "";
  var currentPreview = null;
  var previewWarning = "";
  var loadingPreview = false;
  var importing = false;

  // The rest is in Settings.
  var THEMES = [
    "default-dark", "oled-black", "graphite", "midnight", "nord-dark",
    "catppuccin-mocha", "tokyo-night", "rose-pine", "clean-light", "catppuccin-latte",
  ];

  var PRIVACY_KEYS = [
    "adBlocker",
    "resistFingerprinting",
    "blockWebgl",
    "blockWebgpu",
    "webrtcIpProtection",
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
    $("welcome-skip").hidden = step === TOTAL_STEPS;
    $("w-back").hidden = step === 1;
    $("w-next").hidden = step === TOTAL_STEPS;
    $("w-finish").hidden = step !== TOTAL_STEPS;
    if (step === 4 && !browsersScanned) scanBrowsers();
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

    // Three bands: [x, y, width, height, colour]. The CSS rounds the corners.
    var bands = {
      fr: [[0, 0, 7, 14, "#27408b"], [6.67, 0, 6.66, 14, "#f4f6fa"], [13.33, 0, 6.67, 14, "#d63b47"]],
      ru: [[0, 0, 20, 4.67, "#f4f6fa"], [0, 4.67, 20, 4.66, "#2a55b0"], [0, 9.33, 20, 4.67, "#d63b47"]],
    }[code];
    if (bands) {
      bands.forEach(function (b) {
        svg.appendChild(svgEl("rect", { x: b[0], y: b[1], width: b[2], height: b[3], fill: b[4] }));
      });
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

  function createMiniThemePreview(id) {
    var preview = document.createElement("span");
    preview.className = "theme-preview";
    preview.setAttribute("data-theme-preview", id);
    preview.setAttribute("aria-hidden", "true");

    var tabs = document.createElement("span");
    tabs.className = "tp-tabs";

    var dots = document.createElement("span");
    dots.className = "tp-dots";
    dots.appendChild(document.createElement("i"));
    dots.appendChild(document.createElement("i"));
    dots.appendChild(document.createElement("i"));

    var tab = document.createElement("span");
    tab.className = "tp-tab";
    var tabIcon = document.createElement("span");
    tabIcon.className = "tp-tab-icon";
    var tabBar = document.createElement("span");
    tabBar.className = "tp-tab-bar";
    var tabX = document.createElement("span");
    tabX.className = "tp-tab-x";
    tab.appendChild(tabIcon);
    tab.appendChild(tabBar);
    tab.appendChild(tabX);

    var plus = document.createElement("span");
    plus.className = "tp-plus";

    tabs.appendChild(dots);
    tabs.appendChild(tab);
    tabs.appendChild(plus);

    var nav = document.createElement("span");
    nav.className = "tp-nav";

    var arrows = document.createElement("span");
    arrows.className = "tp-arrows";
    arrows.appendChild(document.createElement("i"));
    arrows.appendChild(document.createElement("i"));

    var omni = document.createElement("span");
    omni.className = "tp-omni";

    var tools = document.createElement("span");
    tools.className = "tp-tools";
    tools.appendChild(document.createElement("i"));
    tools.appendChild(document.createElement("i"));

    nav.appendChild(arrows);
    nav.appendChild(omni);
    nav.appendChild(tools);

    preview.appendChild(tabs);
    preview.appendChild(nav);
    return preview;
  }

  function applyLook() {
    var a = config.appearance;
    MB.applyAppearance(Object.assign({}, a, { resolvedTheme: a.colorMode === "light" ? a.lightTheme : a.theme }));
  }

  function buildThemeGrid() {
    var grid = $("w-theme-grid");
    grid.textContent = "";
    THEMES.forEach(function (id) {
      var btn = document.createElement("button");
      btn.type = "button";
      btn.className = "theme-card";
      btn.dataset.themeId = id;
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", "false");

      var preview = createMiniThemePreview(id);

      var name = document.createElement("span");
      name.className = "theme-name";
      name.textContent = MB.t("settings.appearance.themes." + id);

      btn.appendChild(preview);
      btn.appendChild(name);
      btn.addEventListener("click", function () {
        if (!config) return;
        var light = MB.THEMES.light.indexOf(id) !== -1;
        config.appearance[light ? "lightTheme" : "theme"] = id;
        config.appearance.colorMode = light ? "light" : "dark";
        applyLook();
        renderAppearance();
        saveConfig();
      });
      grid.appendChild(btn);
    });
  }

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
    var look = document.documentElement;
    var theme = look.dataset.theme || "default-dark";
    var accent = getComputedStyle(look).getPropertyValue("--accent").trim().toLowerCase();
    var layout = (config && config.appearance && config.appearance.layout) || "standard";

    document.querySelectorAll("#w-theme-grid .theme-card").forEach(function (card) {
      var on = card.dataset.themeId === theme;
      card.classList.toggle("selected", on);
      card.setAttribute("aria-checked", on ? "true" : "false");
      var label = card.querySelector(".theme-name");
      if (label) label.textContent = MB.t("settings.appearance.themes." + card.dataset.themeId);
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
    browsersScanned = true;
    scanningBrowsers = true;
    renderBrowsers();
    MB.send({ cmd: "detectBrowsers" });
  }

  function requestPreview() {
    var b = selectedBrowser();
    if (!b) return;
    loadingPreview = true;
    currentPreview = null;
    renderPreview();
    MB.send({ cmd: "previewBrowser", browserId: b.id, historyRange: "days90" });
  }

  function setHint(text) {
    var hint = $("w-browsers-hint");
    hint.hidden = !text;
    hint.textContent = text || "";
  }

  function number(n) {
    return (n || 0).toLocaleString(MB.meta.language || "en");
  }

  function renderPreview() {
    var p = loadingPreview ? null : currentPreview;
    $("w-preview-grid").hidden = !p;
    if (scanningBrowsers || !selectedBrowser()) return;
    setHint(loadingPreview ? MB.t("settings.migration.previewLoading") : p && previewWarning);
    if (!p) return;
    $("w-count-bookmarks").textContent = number(p.bookmarksCount);
    $("w-count-folders").textContent = number(p.foldersCount);
    $("w-count-history").textContent = number(p.historyCount);
  }

  function renderBrowsers() {
    var cards = $("w-browser-cards");
    var scanBtn = $("w-scan-browsers");
    var importBtn = $("w-import-btn");
    cards.textContent = "";

    if (scanningBrowsers) {
      scanBtn.disabled = true;
      cards.hidden = true;
      importBtn.disabled = true;
      setHint(MB.t("settings.migration.detecting"));
      return;
    }
    scanBtn.disabled = false;
    if (!detectedBrowsers.length) {
      cards.hidden = true;
      importBtn.disabled = true;
      setHint(browsersScanned ? MB.t("settings.migration.noBrowsers") : "");
      return;
    }
    if (!selectedBrowser()) {
      selectedBrowserId = detectedBrowsers[0].id;
    }
    cards.hidden = false;
    importBtn.disabled = importing || !selectedBrowser();
    renderPreview();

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
        selectedBrowserId = b.id;
        renderBrowsers();
        requestPreview();
      });
      cards.appendChild(card);
    });
  }

  $("w-scan-browsers").addEventListener("click", scanBrowsers);

  $("w-import-btn").addEventListener("click", function () {
    var b = selectedBrowser();
    if (!b || importing) return;
    importing = true;
    $("w-import-btn").disabled = true;
    $("w-import-status").hidden = true;
    $("w-import-progress").hidden = false;
    $("w-import-progress-label").textContent = MB.t("settings.migration.progressReading");
    $("w-import-progress-bar").style.transform = "scaleX(0.05)";
    MB.send({
      cmd: "importFromBrowser",
      browserId: b.id,
      bookmarks: true,
      preserveFolders: true,
      history: true,
      historyRange: "days90",
      quickLinks: true,
      searchEngines: true,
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
  $("w-open-default-apps").addEventListener("click", function () { MB.send({ cmd: "openDefaultApps" }); });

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

  window.mbReceive = function (msg) {
    if (!msg) return;

    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }

    if (msg.type === "browsers") {
      scanningBrowsers = false;
      detectedBrowsers = Array.isArray(msg.browsers) ? msg.browsers : [];
      renderBrowsers();
      if (detectedBrowsers.length && (!currentPreview || currentPreview.browserId !== selectedBrowserId)) {
        requestPreview();
      }
      return;
    }

    if (msg.type === "browserPreview") {
      // The answer about the browser chosen before can come last.
      if (msg.preview.browserId !== selectedBrowserId) return;
      loadingPreview = false;
      currentPreview = msg.preview;
      previewWarning = msg.warning || "";
      renderPreview();
      return;
    }

    if (msg.type === "importProgress") {
      $("w-import-progress").hidden = false;
      var pct = Math.max(0, Math.min(100, Number(msg.percent) || 0));
      var key = "settings.migration.progressReading";
      if (msg.stage === "history") key = "settings.migration.progressHistory";
      else if (msg.stage === "search") key = "settings.migration.progressSearch";
      else if (msg.stage === "saving") key = "settings.migration.progressSaving";
      $("w-import-progress-label").textContent = MB.t(key);
      $("w-import-progress-bar").style.transform = "scaleX(" + (pct / 100) + ")";
      return;
    }

    if (msg.type === "importResult" || msg.type === "importFailed") {
      importing = false;
      $("w-import-progress").hidden = true;
      $("w-import-btn").disabled = !selectedBrowser();
      var status = $("w-import-status");
      status.hidden = false;
      if (msg.ok !== true) {
        status.textContent = MB.t("settings.migration.importFailed", { error: msg.error || "" });
      } else {
        status.textContent = MB.t("settings.migration.importDone", {
          bookmarks: number(msg.bookmarksImported != null ? msg.bookmarksImported : msg.bookmarksAdded),
          history: number(msg.historyImported != null ? msg.historyImported : msg.historyAdded),
          links: number(msg.quickLinksAdded),
        }) + (msg.warning ? " " + msg.warning : "");
      }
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
    MB.applyAppearance(msg.appearance || config.appearance);
    renderAllText();
  };

  MB.applyI18n();
  document.title = MB.t("welcome.title");
  buildThemeGrid();
  buildSwatches();
  renderLanguages();
  renderAppearance();
  setStep(1);
  MB.send({ cmd: "getState" });
})();
