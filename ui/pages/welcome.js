// 5-step onboarding wizard. Calm, zero telemetry, live theme & locale updates.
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
  var loadingPreview = false;
  var importing = false;

  var THEMES = [
    "default-dark",
    "oled-black",
    "graphite",
    "midnight",
    "nord-dark",
    "clean-light",
    "catppuccin-mocha",
    "tokyo-night",
    "rose-pine",
    "warm-charcoal",
  ];

  var ACCENTS = [
    "#5e8bff",
    "#8b7bff",
    "#c678dd",
    "#ff6b8b",
    "#f5a524",
    "#4cc38a",
    "#2ec4b6",
    "#9aa4b2",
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
    clipboardPermissionsGuard: true,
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

  var BROWSER_COLORS = {
    chrome: 210,
    edge: 196,
    brave: 18,
    firefox: 28,
    zen: 260,
    arc: 335,
    opera: 0,
    vivaldi: 352,
    chromium: 215,
    librewolf: 192,
    waterfox: 205,
  };

  function saveConfig() {
    if (!config) return;
    MB.send({ cmd: "saveConfig", config: config });
  }

  function ensureConfig(c) {
    if (!c) return;
    if (!c.appearance) c.appearance = {};
    if (!c.privacy) c.privacy = {};
    if (!c.adblock) c.adblock = { enabled: c.privacy.adBlocker !== false };
    if (!c.performance) c.performance = { memorySaver: true, sleepAfter: "15m" };
    if (!c.performance.energySaver) c.performance.energySaver = { mode: "off", showToolbarIndicator: true };
  }

  function setStep(next) {
    step = Math.max(1, Math.min(TOTAL_STEPS, next));
    for (var i = 1; i <= TOTAL_STEPS; i++) {
      var sec = $("w-step-" + i);
      var show = i === step;
      sec.hidden = !show;
      if (show) {
        sec.classList.remove("mb-section-enter");
        void sec.offsetWidth;
        sec.classList.add("mb-section-enter");
      }
    }
    document.querySelectorAll("[data-step-dot]").forEach(function (dot) {
      var n = Number(dot.dataset.stepDot);
      dot.classList.toggle("active", n === step);
      dot.classList.toggle("done", n < step);
    });
    $("welcome-skip").hidden = step === TOTAL_STEPS;
    $("w-back").disabled = step === 1;
    $("w-next").hidden = step === TOTAL_STEPS;
    $("w-finish").hidden = step !== TOTAL_STEPS;

    if (step === 4 && !browsersScanned) {
      scanBrowsers();
    }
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
    ];
  }

  function renderLanguages() {
    var grid = $("w-lang-grid");
    grid.textContent = "";
    var current = (config && config.language) || MB.meta.language || "en";
    availableLanguages().forEach(function (item) {
      var btn = document.createElement("button");
      btn.type = "button";
      var on = item.code === current;
      btn.className = "welcome-choice" + (on ? " selected" : "");
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", on ? "true" : "false");

      var title = document.createElement("span");
      title.className = "welcome-choice-title";
      title.textContent = item.name;
      btn.appendChild(title);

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

      var preview = document.createElement("span");
      preview.className = "theme-preview";
      preview.setAttribute("data-theme-preview", id);
      preview.setAttribute("aria-hidden", "true");
      var bar = document.createElement("span");
      bar.className = "theme-preview-bar";
      var body = document.createElement("span");
      body.className = "theme-preview-body";
      body.appendChild(document.createElement("span"));
      preview.appendChild(bar);
      preview.appendChild(body);

      var name = document.createElement("span");
      name.className = "theme-name";
      name.textContent = MB.t("settings.appearance.themes." + id);

      btn.appendChild(preview);
      btn.appendChild(name);
      btn.addEventListener("click", function () {
        if (!config) return;
        config.appearance.theme = id;
        MB.applyAppearance(config.appearance);
        renderAppearance();
        saveConfig();
      });
      grid.appendChild(btn);
    });
  }

  function buildSwatches() {
    var box = $("w-swatches");
    box.textContent = "";
    ACCENTS.forEach(function (color) {
      var b = document.createElement("button");
      b.type = "button";
      b.className = "swatch";
      b.dataset.color = color;
      b.style.setProperty("--c", color);
      b.setAttribute("aria-label", color);
      b.addEventListener("click", function () {
        if (!config) return;
        config.appearance.accentColor = color;
        MB.applyAppearance(config.appearance);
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
      MB.applyAppearance(config.appearance);
      saveConfig();
    });
  });

  function renderAppearance() {
    var theme = (config && config.appearance && config.appearance.theme) || "default-dark";
    var accent = ((config && config.appearance && config.appearance.accentColor) || "#5e8bff").toLowerCase();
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
    if (!sel) return;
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
    $("w-adblock").checked = config.adblock.enabled !== false;
    var sa = config.performance.memorySaver === false ? "never" : (config.performance.sleepAfter || "15m");
    $("w-sleep-after").value = sa === "10m" ? "15m" : sa;
  }

  // ------------------------------------------------------------------
  // Step 4: Browser Import
  // ------------------------------------------------------------------

  function addStat(container, num, label) {
    var box = document.createElement("div");
    box.className = "preview-stat";
    var v = document.createElement("span");
    v.className = "preview-stat-num";
    v.textContent = String(num != null ? num : 0);
    var l = document.createElement("span");
    l.className = "preview-stat-label";
    l.textContent = label;
    box.appendChild(v);
    box.appendChild(l);
    container.appendChild(box);
  }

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

  function renderPreview() {
    var grid = $("w-preview-grid");
    var hint = $("w-browsers-hint");
    grid.textContent = "";
    if (loadingPreview) {
      grid.hidden = true;
      hint.textContent = MB.t("settings.migration.previewLoading");
      return;
    }
    if (!currentPreview) {
      grid.hidden = true;
      return;
    }
    grid.hidden = false;
    hint.textContent = MB.t("settings.migration.previewSummary", {
      bookmarks: currentPreview.bookmarksCount || 0,
      folders: currentPreview.foldersCount || 0,
      history: currentPreview.historyCount || 0,
    });
    addStat(grid, currentPreview.bookmarksCount || 0, MB.t("settings.migration.importBookmarks"));
    addStat(grid, currentPreview.foldersCount || 0, MB.t("settings.migration.foldersAdded"));
    addStat(grid, currentPreview.historyCount || 0, MB.t("settings.migration.importHistory"));
  }

  function renderBrowsers() {
    var cards = $("w-browser-cards");
    var hint = $("w-browsers-hint");
    var scanBtn = $("w-scan-browsers");
    var importBtn = $("w-import-btn");
    cards.textContent = "";

    if (scanningBrowsers) {
      scanBtn.disabled = true;
      cards.hidden = true;
      importBtn.disabled = true;
      hint.textContent = MB.t("settings.migration.detecting");
      return;
    }
    scanBtn.disabled = false;
    if (!detectedBrowsers.length) {
      cards.hidden = true;
      importBtn.disabled = true;
      hint.textContent = browsersScanned ? MB.t("settings.migration.noBrowsers") : "";
      return;
    }
    if (!selectedBrowser()) {
      selectedBrowserId = detectedBrowsers[0].id;
    }
    cards.hidden = false;
    importBtn.disabled = importing || !selectedBrowser();
    if (!loadingPreview && !currentPreview) hint.textContent = "";

    detectedBrowsers.forEach(function (b) {
      var card = document.createElement("button");
      card.type = "button";
      var isSel = b.id === selectedBrowserId;
      card.className = "browser-card" + (isSel ? " selected" : "");
      card.setAttribute("role", "radio");
      card.setAttribute("aria-checked", isSel ? "true" : "false");

      var badge = document.createElement("span");
      badge.className = "browser-badge";
      var hue = BROWSER_COLORS[(b.iconId || "").toLowerCase()];
      if (typeof hue !== "number") hue = MB.hueFor(b.name || "B");
      badge.style.setProperty("--hue", String(hue));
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
      cmd: "importFrom" + "BrowserV3",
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
      if (detectedBrowsers.length && !currentPreview) {
        requestPreview();
      }
      return;
    }

    if (msg.type === "browserPreview") {
      loadingPreview = false;
      currentPreview = msg.preview || null;
      renderPreview();
      return;
    }

    if (msg.type === "importProgress") {
      $("w-import-progress").hidden = false;
      var pct = Math.max(0, Math.min(100, Number(msg.percent) || 0));
      var key = "settings.migration.progressReading";
      if (msg.stage === "history") key = "settings.migration.progressHistory";
      else if (msg.stage === "searchEngines") key = "settings.migration.progressSearch";
      else if (msg.stage === "saving" || msg.stage === "done") key = "settings.migration.progressSaving";
      $("w-import-progress-label").textContent = MB.t(key);
      $("w-import-progress-bar").style.transform = "scaleX(" + (pct / 100) + ")";
      return;
    }

    if (msg.type === "importResult") {
      importing = false;
      $("w-import-progress").hidden = true;
      $("w-import-btn").disabled = !selectedBrowser();
      var status = $("w-import-status");
      status.hidden = false;
      if (msg.ok === false) {
        status.textContent = MB.t("settings.migration.importFailed", { error: msg.error || "" });
      } else {
        status.textContent = MB.t("settings.migration.importDone", {
          bookmarks: msg.bookmarksImported != null ? msg.bookmarksImported : (msg.bookmarksAdded || 0),
          history: msg.historyImported != null ? msg.historyImported : (msg.historyAdded || 0),
          links: msg.quickLinksAdded || 0,
        });
      }
      return;
    }

    if (msg.type === "latestImportBatch" || msg.type === "importUndone") {
      return;
    }

    if (msg.type === "powerStatus") {
      if (msg.status) powerStatus = msg.status;
      if (Array.isArray(msg.availableModes)) availableEnergyModes = msg.availableModes;
      renderEnergyOptions();
      return;
    }

    if (msg.type !== "state") return;

    config = msg.config;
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
