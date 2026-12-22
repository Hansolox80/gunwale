// Settings page (11-section architecture).
// Controls bind to config paths via data-bind or radio names.
// Every change saves immediately; Rust validates and echoes canonical state.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var config = null;
  var lastStats = null;
  var isPrivate = false;
  var powerStatus = { hasBattery: false, onBattery: false, batteryPercent: null };
  var energySaverActive = false;
  var availableEnergyModes = ["off", "always"];
  var autostartEnabled = false;
  var autostartBlocked = false;
  var autostartMessage = "";
  var startupPagesDraftMode = false;
  var activeSectionId = null;
  var renderedEnergyModesKey = "";

  var saveTimer = null;
  var toastTimer = null;
  var customRulesTimer = null;
  var greetingTimer = null;
  var customUrlError = false;
  var folderError = false;
  var clearError = false;

  // Migration state
  var browsersScanned = false;
  var scanningBrowsers = false;
  var detectedBrowsers = [];
  var selectedBrowserId = "";
  var currentPreview = null;
  var loadingPreview = false;
  var importingBrowser = false;
  var pendingFileImport = null;
  var wizardStep = 1;
  var latestBatch = null;
  var undoArmed = false;
  var undoArmTimer = null;

  var adblockUpdateState = "idle"; // idle | updating | updated | upToDate | error
  var adblockSources = [];
  var adblockRuleCount = 0;
  var wallpaperUrl = null;

  // Userscripts state
  var userRules = [];
  var editingRuleIndex = null;

  // Updates state
  var updateState = { status: "idle", info: null, currentVersion: "", errorKey: "" };

  // Lazy Vault state (loaded ONLY when user opens #autofill)
  var vaultLoaded = false;
  var activeVaultTab = "passwords";
  var vaultPasswords = [];
  var vaultPayments = [];
  var vaultContacts = [];
  var vaultDocuments = [];
  var vaultCounts = { passwords: 0, payments: 0, contacts: 0, documents: 0 };
  var revealedPasswordIds = {};
  var revealedDocumentIds = {};
  var editingPasswordId = 0;
  var editingPaymentId = 0;
  var editingContactId = 0;
  var editingDocumentId = 0;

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

  var DEFAULT_CUSTOM_THEME = {
    baseColor: "#0f1117",
    surfaceColor: "#181c26",
    accentColor: "#5e8bff",
    borderIntensity: "subtle",
  };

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

  var CLEAR_LABEL_KEYS = {
    history: "settings.privacy.clearHistory",
    cache: "settings.privacy.clearCache",
    cookies: "settings.privacy.clearCookies",
    downloads: "settings.privacy.clearDownloads",
    favicons: "settings.privacy.clearFavicons",
    sitePrefs: "settings.privacy.clearSitePrefs",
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

  var ENERGY_MODE_KEYS = {
    off: "settings.performance.energyOff",
    below20: "settings.performance.energyBelow20",
    onBattery: "settings.performance.energyOnBattery",
    always: "settings.performance.energyAlways",
  };

  document.title = MB.t("settings.title");
  MB.applyI18n();

  // ------------------------------------------------------------------
  // Helpers
  // ------------------------------------------------------------------

  function getPath(obj, path) {
    return path.split(".").reduce(function (o, k) { return o == null ? undefined : o[k]; }, obj);
  }

  function setPath(obj, path, value) {
    var keys = path.split(".");
    var last = keys.pop();
    var target = keys.reduce(function (o, k) {
      if (o[k] == null || typeof o[k] !== "object") o[k] = {};
      return o[k];
    }, obj);
    target[last] = value;
  }

  function isHexColor(s) {
    return typeof s === "string" && /^#[0-9a-f]{6}$/i.test(s);
  }

  function hexTextColorForBg(hex) {
    if (!isHexColor(hex)) return "#eef1f6";
    var n = parseInt(hex.slice(1), 16);
    var r = (n >> 16) & 255;
    var g = (n >> 8) & 255;
    var b = n & 255;
    return (0.299 * r + 0.587 * g + 0.114 * b) < 140 ? "#eef1f6" : "#14171f";
  }

  function resolveThemeLocal(a) {
    if (!a) return "default-dark";
    var mode = a.colorMode || "dark";
    var theme = a.theme || "default-dark";
    if (mode === "light") return "clean-light";
    if (mode === "system") {
      var sysDark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
      if (!sysDark) return "clean-light";
      return theme === "clean-light" ? "default-dark" : theme;
    }
    return theme === "clean-light" ? "default-dark" : theme;
  }

  function clearEnterAnim(el, cls) {
    if (!el) return;
    if (el._mbEnterTimer) {
      clearTimeout(el._mbEnterTimer);
      el._mbEnterTimer = null;
    }
    if (el._mbEnterHandler) {
      el.removeEventListener("animationend", el._mbEnterHandler);
      el._mbEnterHandler = null;
    }
    el.classList.remove(cls);
  }

  function clearSectionEnterAnims() {
    document.querySelectorAll(".section.mb-section-enter").forEach(function (s) {
      clearEnterAnim(s, "mb-section-enter");
    });
  }

  function applyLocalAppearance() {
    if (!config || !config.appearance) return;
    clearSectionEnterAnims();
    var preview = Object.assign({}, config.appearance, {
      resolvedTheme: resolveThemeLocal(config.appearance),
      energySaverActive: energySaverActive,
    });
    MB.applyAppearance(preview);
  }

  function toast(text) {
    var el = $("toast");
    el.textContent = text;
    el.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { el.classList.remove("show"); }, 1800);
  }

  function save(delay) {
    if (!config) return;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () {
      MB.send({ cmd: "saveConfig", config: config });
      toast(MB.t("settings.saved"));
    }, delay || 0);
  }

  function isValidTemplate(url) {
    return /^https?:\/\/[^\s/?#]+\.[^\s]+$/i.test(url.trim());
  }

  function normalizeStartupUrl(raw) {
    var s = (raw || "").trim();
    if (!s) return "";
    if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(s)) {
      s = "https://" + s;
    }
    try {
      var u = new URL(s);
      if (u.protocol !== "http:" && u.protocol !== "https:") return "";
      return u.href;
    } catch (_) {
      return "";
    }
  }

  function matchesPreset(privacy, preset) {
    if (!privacy) return false;
    for (var i = 0; i < PRIVACY_KEYS.length; i++) {
      var k = PRIVACY_KEYS[i];
      if (!!privacy[k] !== !!preset[k]) return false;
    }
    return true;
  }

  function detectPrivacyProfile(privacy) {
    if (matchesPreset(privacy, STANDARD_PRIVACY)) return "standard";
    if (matchesPreset(privacy, STRICT_PRIVACY)) return "strict";
    return "custom";
  }

  function applyPrivacyPreset(preset, profileName) {
    if (!config) return;
    if (!config.privacy) config.privacy = {};
    if (!config.adblock) config.adblock = {};
    PRIVACY_KEYS.forEach(function (k) {
      config.privacy[k] = preset[k];
    });
    config.privacy.profile = profileName;
    config.adblock.enabled = !!preset.adBlocker;
  }

  function ensureConfigShape(c) {
    if (!c) return;
    if (!c.appearance) c.appearance = {};
    if (!c.appearance.colorMode) c.appearance.colorMode = c.appearance.theme === "clean-light" ? "light" : "dark";
    if (!c.appearance.customTheme) c.appearance.customTheme = Object.assign({}, DEFAULT_CUSTOM_THEME);
    if (!c.appearance.sidePanelPosition) c.appearance.sidePanelPosition = "right";
    if (!c.appearance.tabOverflow) c.appearance.tabOverflow = "shrink";
    if (!c.appearance.hoverCard) {
      c.appearance.hoverCard = { enabled: true, showMemory: true, showPreview: false };
    }
    if (!c.appearance.webFontSize) c.appearance.webFontSize = "medium";
    if (!c.appearance.webFonts) {
      c.appearance.webFonts = { standard: "", serif: "", sans: "", mono: "", minSize: 0 };
    }
    if (!c.appearance.toolbarButtons) {
      c.appearance.toolbarButtons = {
        backForward: true,
        reload: true,
        home: !!c.appearance.showHomeButton,
        tabSearch: true,
        privateWindow: true,
        shield: true,
        star: true,
        downloads: true,
        sleepIndicator: c.appearance.showMemoryIndicator !== false,
        energyIndicator: true,
        sidePanel: false,
        stats: true,
      };
    } else if (typeof c.appearance.toolbarButtons.stats !== "boolean") {
      c.appearance.toolbarButtons.stats = true;
    }
    if (!c.newTab) {
      c.newTab = {
        backgroundMode: "solid",
        gradientPreset: 0,
        hasWallpaper: false,
        imageDim: 45,
        showClock: false,
        clock24h: true,
        showGreeting: false,
        greetingText: "",
        showSearch: true,
        linksColumns: 4,
        linksShape: "rounded",
        showNotes: false,
        hideCustomizeTrigger: false,
      };
    }
    if (!c.privacy) c.privacy = {};
    if (!c.adblock) {
      c.adblock = {
        enabled: c.privacy.adBlocker !== false,
        tier: "standard",
        blockAds: true,
        blockTrackers: true,
        blockAnnoyances: false,
        cosmeticHiding: true,
        customRules: "",
        autoUpdateLists: true,
      };
    }
    if (!c.adblock.tier) c.adblock.tier = "standard";
    if (!c.tabs) {
      c.tabs = {
        closeWindowWithLastTab: false,
        placement: "end",
        focusNewTab: true,
        confirmCloseMultiple: false,
        doubleClick: "none",
        mruCtrlTab: false,
      };
    }
    if (!c.performance) c.performance = {};
    if (!c.performance.energySaver) c.performance.energySaver = { mode: "off", showToolbarIndicator: true };
    if (!c.performance.preload) c.performance.preload = { mode: "off" };
    if (!c.autofill) {
      c.autofill = {
        passwordsEnabled: true,
        offerSavePasswords: true,
        paymentsEnabled: false,
        contactsEnabled: true,
        documentsEnabled: false,
        fillOnlyOnClick: true,
        clipboardClearSecs: 30,
      };
    }
    if (!c.updates) c.updates = { autoCheck: true, channel: "stable" };
    if (!c.downloads) {
      c.downloads = {
        folder: "",
        askBeforeDownload: false,
        showPanelOnComplete: true,
        accelerated: true,
        accelConnections: "auto",
      };
    }
    if (typeof c.downloads.accelerated !== "boolean") c.downloads.accelerated = true;
    if (!c.downloads.accelConnections) c.downloads.accelConnections = "auto";
    if (!c.search) c.search = { engine: "duckDuckGo", customUrl: "" };
    if (!Array.isArray(c.startupPages)) c.startupPages = [];
    if (!c.startupBehavior) c.startupBehavior = c.performance.restoreTabs === false ? "newTab" : "restore";
    if (typeof c.defaultZoom !== "number") c.defaultZoom = 100;
  }

  function triggerEnterAnim(el, cls, cleanupMs) {
    if (!el) return;
    clearEnterAnim(el, cls);
    void el.offsetWidth;
    el.classList.add(cls);
    if (cleanupMs) {
      var finish = function () {
        clearEnterAnim(el, cls);
      };
      el._mbEnterHandler = finish;
      el.addEventListener("animationend", finish, { once: true });
      el._mbEnterTimer = setTimeout(finish, cleanupMs);
    }
  }

  // ------------------------------------------------------------------
  // Double-Confirmation Modal (no alert/confirm/prompt)
  // ------------------------------------------------------------------

  var modalBackdrop = $("modal-backdrop");
  var modalEl = $("modal");
  var modalTitle = $("modal-title");
  var modalDesc = $("modal-desc");
  var modalList = $("modal-list");
  var modalCheckRow = $("modal-check-row");
  var modalAck = $("modal-ack");
  var modalAckLabel = $("modal-ack-label");
  var modalTypeRow = $("modal-type-row");
  var modalTypeLabel = $("modal-type-label");
  var modalTypeInput = $("modal-type-input");
  var modalCancel = $("modal-cancel");
  var modalConfirm = $("modal-confirm");

  var activeModal = null;
  var lastFocused = null;

  function updateModalConfirmState() {
    if (!activeModal) return;
    if (activeModal.mode === "checkbox") {
      modalConfirm.disabled = !modalAck.checked;
    } else if (activeModal.mode === "type") {
      modalConfirm.disabled = modalTypeInput.value.trim() !== activeModal.word;
    } else {
      modalConfirm.disabled = false;
    }
  }

  function closeModal() {
    modalBackdrop.hidden = true;
    activeModal = null;
    if (lastFocused && typeof lastFocused.focus === "function" && document.contains(lastFocused)) {
      lastFocused.focus();
    }
    lastFocused = null;
  }

  function openModal(opts) {
    lastFocused = document.activeElement;
    activeModal = opts;

    modalTitle.textContent = opts.title || "";
    modalDesc.textContent = opts.desc || "";
    modalConfirm.textContent = opts.confirmLabel || MB.t("modal.confirmAction");
    modalConfirm.className = opts.tone === "primary" ? "btn primary" : "btn danger confirm";

    modalList.textContent = "";
    if (Array.isArray(opts.items) && opts.items.length) {
      opts.items.forEach(function (label) {
        var li = document.createElement("li");
        li.textContent = label;
        modalList.appendChild(li);
      });
      modalList.hidden = false;
    } else {
      modalList.hidden = true;
    }

    if (opts.mode === "checkbox") {
      modalCheckRow.hidden = false;
      modalTypeRow.hidden = true;
      modalAck.checked = false;
      modalAckLabel.textContent = opts.ackLabel || "";
    } else if (opts.mode === "type") {
      modalCheckRow.hidden = true;
      modalTypeRow.hidden = false;
      modalTypeLabel.textContent = MB.t("modal.typeToConfirm", { word: opts.word || "" });
      modalTypeInput.value = "";
      modalTypeInput.placeholder = opts.word || "";
    } else {
      modalCheckRow.hidden = true;
      modalTypeRow.hidden = true;
    }

    updateModalConfirmState();
    modalBackdrop.hidden = false;
    triggerEnterAnim(modalBackdrop, "mb-fade-enter", 250);
    triggerEnterAnim(modalEl, "mb-modal-enter", 250);

    setTimeout(function () {
      if (opts.mode === "type") modalTypeInput.focus();
      else if (opts.mode === "checkbox") modalAck.focus();
      else modalConfirm.focus();
    }, 0);
  }

  modalAck.addEventListener("change", updateModalConfirmState);
  modalTypeInput.addEventListener("input", updateModalConfirmState);
  modalTypeInput.addEventListener("keydown", function (e) {
    if (e.key === "Enter" && !modalConfirm.disabled) {
      e.preventDefault();
      modalConfirm.click();
    }
  });

  modalCancel.addEventListener("click", closeModal);
  modalBackdrop.addEventListener("click", function (e) {
    if (e.target === modalBackdrop) closeModal();
  });

  modalConfirm.addEventListener("click", function () {
    if (!activeModal || modalConfirm.disabled) return;
    var cb = activeModal.onConfirm;
    closeModal();
    if (typeof cb === "function") cb();
  });

  document.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && !modalBackdrop.hidden) {
      e.preventDefault();
      e.stopPropagation();
      closeModal();
    }
  });

  // ------------------------------------------------------------------
  // Navigation between 11 sections
  // ------------------------------------------------------------------

  function showSection() {
    var nextId = (location.hash || "#appearance").slice(1);
    if (nextId === "scripts") nextId = "userscripts";
    if (!$(nextId) || !$(nextId).classList.contains("section")) nextId = "appearance";

    var rootData = document.documentElement.dataset;
    var shouldAnimate =
      activeSectionId !== null &&
      activeSectionId !== nextId &&
      rootData.energySaver !== "true" &&
      rootData.motion !== "reduced";

    activeSectionId = nextId;

    document.querySelectorAll(".section").forEach(function (s) {
      var match = s.id === nextId;
      s.hidden = !match;
      if (match && shouldAnimate) {
        triggerEnterAnim(s, "mb-section-enter", 250);
      } else {
        clearEnterAnim(s, "mb-section-enter");
      }
    });
    document.querySelectorAll(".sidebar a").forEach(function (a) {
      a.classList.toggle("active", a.dataset.section === nextId);
    });

    if (nextId === "performance") {
      MB.send({ cmd: "getPowerStatus" });
    }
    if (nextId === "autofill" && !vaultLoaded) {
      vaultLoaded = true;
      MB.send({ cmd: "vaultList" });
    }
    if (nextId === "migration") {
      MB.send({ cmd: "getLatestImportBatch" });
      if (!browsersScanned) scanInstalledBrowsers();
    }
    if (nextId === "userscripts") {
      MB.send({ cmd: "getUserscripts" });
    }
    if (nextId === "newtab") {
      updateNewTabPreview();
    } else {
      syncNewTabPreviewClock();
    }
  }

  window.addEventListener("hashchange", showSection);

  // ------------------------------------------------------------------
  // 1. Appearance: Theme picker, Custom Theme Studio, Accent, Sliders, Typography
  // ------------------------------------------------------------------

  var themeGrid = $("theme-grid");
  var customThemeWrap = $("custom-theme-card-wrap");
  var ctBase = $("ct-base");
  var ctSurface = $("ct-surface");
  var ctAccent = $("ct-accent");
  var ctBaseHex = $("ct-base-hex");
  var ctSurfaceHex = $("ct-surface-hex");
  var ctAccentHex = $("ct-accent-hex");
  var ctContrast = $("ct-contrast");

  themeGrid.querySelectorAll(".theme-card").forEach(function (card) {
    card.addEventListener("click", function () {
      if (!config) return;
      var nextTheme = card.dataset.themeId;
      config.appearance.theme = nextTheme;
      if (nextTheme === "clean-light") {
        config.appearance.colorMode = "light";
      } else if (config.appearance.colorMode === "light") {
        config.appearance.colorMode = "dark";
      }
      applyLocalAppearance();
      renderTheme();
      renderCustomTheme();
      renderBindings();
      save();
    });
  });

  function renderTheme() {
    var current = (config && config.appearance && config.appearance.theme) || "default-dark";
    themeGrid.querySelectorAll(".theme-card").forEach(function (card) {
      var on = card.dataset.themeId === current;
      card.classList.toggle("selected", on);
      card.setAttribute("aria-checked", on ? "true" : "false");
    });
    customThemeWrap.hidden = current !== "custom";
  }

  function renderCustomTheme() {
    if (!config) return;
    var ct = config.appearance.customTheme || DEFAULT_CUSTOM_THEME;
    var base = isHexColor(ct.baseColor) ? ct.baseColor.toLowerCase() : DEFAULT_CUSTOM_THEME.baseColor;
    var surf = isHexColor(ct.surfaceColor) ? ct.surfaceColor.toLowerCase() : DEFAULT_CUSTOM_THEME.surfaceColor;
    var acc = isHexColor(ct.accentColor) ? ct.accentColor.toLowerCase() : DEFAULT_CUSTOM_THEME.accentColor;

    ctBase.value = base;
    ctSurface.value = surf;
    ctAccent.value = acc;
    ctBaseHex.textContent = base;
    ctSurfaceHex.textContent = surf;
    ctAccentHex.textContent = acc;

    var textHex = hexTextColorForBg(base);
    var ratio = MB.contrastRatio ? MB.contrastRatio(base, textHex) : 0;
    var good = ratio >= 4.5;
    ctContrast.className = "contrast-badge " + (good ? "good" : "low");
    ctContrast.textContent = MB.t(good ? "settings.customTheme.contrastGood" : "settings.customTheme.contrastLow") +
      " · " + ratio.toFixed(1) + ":1";

    document.querySelectorAll('input[type="radio"][name="appearance.customTheme.borderIntensity"]').forEach(function (el) {
      el.checked = el.value === (ct.borderIntensity || "subtle");
    });
  }

  function bindCustomColor(input, key) {
    input.addEventListener("input", function () {
      if (!config) return;
      var val = input.value.toLowerCase();
      config.appearance.customTheme[key] = val;
      if (key === "accentColor") config.appearance.accentColor = val;
      applyLocalAppearance();
      renderCustomTheme();
      renderAccent();
      save(200);
    });
  }

  bindCustomColor(ctBase, "baseColor");
  bindCustomColor(ctSurface, "surfaceColor");
  bindCustomColor(ctAccent, "accentColor");

  $("ct-export").addEventListener("click", function () {
    if (!config) return;
    var payload = JSON.stringify(config.appearance.customTheme || DEFAULT_CUSTOM_THEME, null, 2);
    var blob = new Blob([payload], { type: "application/json" });
    var url = URL.createObjectURL(blob);
    var a = document.createElement("a");
    a.href = url;
    a.download = "custom-theme.json";
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
  });

  $("ct-import").addEventListener("click", function () {
    $("ct-import-file").click();
  });

  $("ct-import-file").addEventListener("change", function (e) {
    var file = e.target.files && e.target.files[0];
    e.target.value = "";
    if (!file || !config) return;
    var reader = new FileReader();
    reader.onload = function () {
      try {
        var parsed = JSON.parse(String(reader.result || ""));
        var okBorders = ["none", "subtle", "crisp"];
        if (
          !parsed ||
          typeof parsed !== "object" ||
          !isHexColor(parsed.baseColor) ||
          !isHexColor(parsed.surfaceColor) ||
          !isHexColor(parsed.accentColor)
        ) {
          toast(MB.t("settings.customTheme.invalidFile"));
          return;
        }
        var borders = okBorders.indexOf(parsed.borderIntensity) !== -1 ? parsed.borderIntensity : "subtle";
        config.appearance.theme = "custom";
        config.appearance.colorMode = "dark";
        config.appearance.customTheme = {
          baseColor: parsed.baseColor.toLowerCase(),
          surfaceColor: parsed.surfaceColor.toLowerCase(),
          accentColor: parsed.accentColor.toLowerCase(),
          borderIntensity: borders,
        };
        config.appearance.accentColor = parsed.accentColor.toLowerCase();
        config.appearance.borderIntensity = borders;
        applyLocalAppearance();
        renderTheme();
        renderCustomTheme();
        renderAccent();
        renderBindings();
        save(0);
        toast(MB.t("settings.customTheme.imported"));
      } catch (_) {
        toast(MB.t("settings.customTheme.invalidFile"));
      }
    };
    reader.readAsText(file);
  });

  $("ct-reset").addEventListener("click", function () {
    if (!config) return;
    config.appearance.customTheme = Object.assign({}, DEFAULT_CUSTOM_THEME);
    config.appearance.accentColor = DEFAULT_CUSTOM_THEME.accentColor;
    config.appearance.borderIntensity = DEFAULT_CUSTOM_THEME.borderIntensity;
    applyLocalAppearance();
    renderCustomTheme();
    renderAccent();
    renderBindings();
    save(0);
  });

  // Accent swatches
  var swatchBox = $("swatches");
  var customWrap = $("custom-color-wrap");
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
      if (config.appearance.theme === "custom") {
        config.appearance.customTheme.accentColor = color;
        renderCustomTheme();
      }
      applyLocalAppearance();
      renderAccent();
      save();
    });
    swatchBox.insertBefore(b, customWrap);
  });

  $("custom-color").addEventListener("input", function (e) {
    if (!config) return;
    var val = e.target.value.toLowerCase();
    config.appearance.accentColor = val;
    if (config.appearance.theme === "custom") {
      config.appearance.customTheme.accentColor = val;
      renderCustomTheme();
    }
    applyLocalAppearance();
    renderAccent();
    save(250);
  });

  function renderAccent() {
    var current = ((config && config.appearance && config.appearance.accentColor) || "").toLowerCase();
    var preset = false;
    swatchBox.querySelectorAll(".swatch").forEach(function (s) {
      var on = s.dataset.color === current;
      preset = preset || on;
      s.classList.toggle("selected", on);
    });
    customWrap.classList.toggle("selected", !preset);
    $("custom-color").value = current || "#5e8bff";
  }

  // Default zoom slider (50% - 200%)
  var defaultZoomInput = $("default-zoom");
  var defaultZoomVal = $("default-zoom-val");

  defaultZoomInput.addEventListener("input", function () {
    var v = Number(defaultZoomInput.value) || 100;
    defaultZoomVal.textContent = v + "%";
    MB.syncRange(defaultZoomInput);
    if (!config) return;
    config.defaultZoom = v;
    save(250);
  });

  function renderZoom() {
    var v = (config && typeof config.defaultZoom === "number") ? config.defaultZoom : 100;
    defaultZoomInput.value = String(v);
    defaultZoomVal.textContent = v + "%";
    MB.syncRange(defaultZoomInput);
  }

  // Web font minimum size slider (0 - 24px)
  var webFontMinInput = $("web-font-min-size");
  var webFontMinVal = $("web-font-min-size-val");

  webFontMinInput.addEventListener("input", function () {
    var v = Math.max(0, Math.min(24, Number(webFontMinInput.value) || 0));
    webFontMinVal.textContent = v + "px";
    MB.syncRange(webFontMinInput);
    if (!config) return;
    config.appearance.webFonts.minSize = v;
    save(250);
  });

  function renderWebFontMinSize() {
    var v = (config && config.appearance && config.appearance.webFonts && typeof config.appearance.webFonts.minSize === "number")
      ? config.appearance.webFonts.minSize
      : 0;
    webFontMinInput.value = String(v);
    webFontMinVal.textContent = v + "px";
    MB.syncRange(webFontMinInput);
  }

  // Language selectors (#language-select in Appearance + #language in About)
  var langSelects = [$("language-select"), $("language")];

  function availableLanguages() {
    if (Array.isArray(MB.meta.languages) && MB.meta.languages.length) {
      return MB.meta.languages;
    }
    return [{ code: MB.meta.language || "en", name: MB.meta.languageName || "English" }];
  }

  function renderLanguages() {
    var langs = availableLanguages();
    var current = (config && config.language) || MB.meta.language || "en";
    langSelects.forEach(function (sel) {
      if (!sel) return;
      sel.textContent = "";
      langs.forEach(function (item) {
        var opt = document.createElement("option");
        opt.value = item.code;
        opt.textContent = item.name;
        sel.appendChild(opt);
      });
      sel.value = current;
      if (sel.value !== current && langs.length) {
        sel.value = langs[0].code;
      }
    });
  }

  langSelects.forEach(function (sel) {
    if (!sel) return;
    sel.addEventListener("change", function () {
      if (!config) return;
      var next = sel.value;
      config.language = next;
      langSelects.forEach(function (other) {
        if (other && other !== sel) other.value = next;
      });
      save(0);
    });
  });

  renderLanguages();

  // ------------------------------------------------------------------
  // 3. New Tab settings & Quick Presets
  // ------------------------------------------------------------------

  var ntGradientRow = $("nt-gradient-row");
  var ntGradientGrid = $("nt-gradient-grid");
  var ntImageRow = $("nt-image-row");
  var ntWallpaperPreview = $("nt-wallpaper-preview");
  var ntWallpaperDimOverlay = $("nt-wallpaper-dim-overlay");
  var ntClearImageBtn = $("nt-clear-image");
  var ntImageDim = $("nt-image-dim");
  var ntImageDimVal = $("nt-image-dim-val");
  var ntGreetingText = $("nt-greeting-text");
  var ntPreviewStage = $("nt-preview-stage");
  var ntPvBg = $("nt-pv-bg");
  var ntPvDim = $("nt-pv-dim");
  var ntPvWordmark = $("nt-pv-wordmark");
  var ntPvVer = $("nt-pv-ver");
  var ntPvClock = $("nt-pv-clock");
  var ntPvGreeting = $("nt-pv-greeting");
  var ntPvSearch = $("nt-pv-search");
  var ntPvLinks = $("nt-pv-links");
  var ntPvNotes = $("nt-pv-notes");
  var ntOpenNewTabBtn = $("nt-open-newtab");
  var ntPreviewClockTimer = null;

  function formatPreviewTime(date, use24h) {
    try {
      return new Intl.DateTimeFormat(MB.meta.language || undefined, {
        hour: "2-digit",
        minute: "2-digit",
        hour12: !use24h,
      }).format(date);
    } catch (_) {
      var h = date.getHours();
      var m = String(date.getMinutes()).padStart(2, "0");
      if (use24h) return String(h).padStart(2, "0") + ":" + m;
      var suffix = h >= 12 ? "PM" : "AM";
      var h12 = h % 12 || 12;
      return h12 + ":" + m + " " + suffix;
    }
  }

  function updateNewTabPreviewClockAndGreeting() {
    if (!config || !config.newTab) return;
    var nt = config.newTab;
    var now = new Date();
    var showClock = !!nt.showClock;
    if (ntPvClock) {
      ntPvClock.hidden = !showClock;
      if (showClock) {
        var nextClock = formatPreviewTime(now, nt.clock24h !== false);
        if (ntPvClock.textContent !== nextClock) ntPvClock.textContent = nextClock;
      }
    }
    var showGreeting = !!nt.showGreeting;
    if (ntPvGreeting) {
      ntPvGreeting.hidden = !showGreeting;
      if (showGreeting) {
        var h = now.getHours();
        var key = h < 12 ? "newtab.greetingMorning" : h < 18 ? "newtab.greetingAfternoon" : "newtab.greetingEvening";
        var base = MB.t(key);
        var custom = (nt.greetingText || "").trim();
        var nextGreeting = custom ? base + ", " + custom : base;
        if (ntPvGreeting.textContent !== nextGreeting) ntPvGreeting.textContent = nextGreeting;
      }
    }
  }

  function syncNewTabPreviewClock() {
    var shouldTick = activeSectionId === "newtab" && !document.hidden && !!(config && config.newTab && config.newTab.showClock);
    if (shouldTick) {
      if (ntPreviewClockTimer === null) {
        ntPreviewClockTimer = setInterval(function () {
          if (activeSectionId !== "newtab" || document.hidden || !config || !config.newTab || !config.newTab.showClock) {
            syncNewTabPreviewClock();
            return;
          }
          updateNewTabPreviewClockAndGreeting();
        }, 30000);
      }
    } else if (ntPreviewClockTimer !== null) {
      clearInterval(ntPreviewClockTimer);
      ntPreviewClockTimer = null;
    }
  }

  function updateNewTabPreview() {
    if (!ntPreviewStage || !config || !config.newTab) return;
    var nt = config.newTab;
    var mode = nt.backgroundMode || "solid";
    var grad = Math.max(0, Math.min(3, Number(nt.gradientPreset) || 0));
    var dim = typeof nt.imageDim === "number" ? Math.max(0, Math.min(85, nt.imageDim)) : 45;
    var hasImg = !!nt.hasWallpaper && !!wallpaperUrl;

    var visualBg = mode === "image" ? (hasImg ? "image" : "solid") : (mode === "gradient" ? "gradient" : "solid");
    ntPreviewStage.dataset.bg = visualBg;
    ntPreviewStage.dataset.grad = String(grad);

    if (ntPvBg) {
      ntPvBg.style.backgroundImage = visualBg === "image" ? 'url("' + wallpaperUrl.replace(/"/g, "") + '")' : "";
    }
    if (ntPvDim) {
      ntPvDim.style.opacity = visualBg === "image" ? String(dim / 100) : "0";
    }

    if (ntPvWordmark) {
      var appName = (MB.meta && MB.meta.appName) ? String(MB.meta.appName).toUpperCase() : "";
      if (ntPvWordmark.textContent !== appName) ntPvWordmark.textContent = appName;
    }
    if (ntPvVer) {
      var displayVer = (MB.meta && MB.meta.displayVersion) ? String(MB.meta.displayVersion) : "";
      if (ntPvVer.textContent !== displayVer) ntPvVer.textContent = displayVer;
      ntPvVer.hidden = !displayVer;
    }

    updateNewTabPreviewClockAndGreeting();

    if (ntPvSearch) ntPvSearch.hidden = !nt.showSearch;
    if (ntPvNotes) ntPvNotes.hidden = !nt.showNotes;

    if (ntPvLinks) {
      var cols = Number(nt.linksColumns);
      if (cols !== 4 && cols !== 6 && cols !== 8) cols = 4;
      ntPvLinks.dataset.cols = String(cols);
      var shape = nt.linksShape === "square" || nt.linksShape === "circle" ? nt.linksShape : "rounded";
      ntPvLinks.dataset.shape = shape;
    }

    syncNewTabPreviewClock();
  }

  if (ntOpenNewTabBtn) {
    ntOpenNewTabBtn.addEventListener("click", function () {
      MB.send({ cmd: "newTab" });
    });
  }

  function applyNewTabPreset(patch) {
    if (!config) return;
    Object.assign(config.newTab, patch);
    renderBindings();
    renderNewTabPrefs();
    save(0);
  }

  $("nt-preset-minimal").addEventListener("click", function () {
    applyNewTabPreset({
      backgroundMode: "solid",
      showClock: false,
      showGreeting: false,
      showSearch: true,
      showNotes: false,
      linksColumns: 4,
    });
  });

  $("nt-preset-focus").addEventListener("click", function () {
    applyNewTabPreset({
      backgroundMode: "gradient",
      showClock: true,
      showGreeting: true,
      showSearch: true,
      showNotes: false,
      linksColumns: 4,
    });
  });

  $("nt-preset-dashboard").addEventListener("click", function () {
    applyNewTabPreset({
      showClock: true,
      showGreeting: true,
      showSearch: true,
      showNotes: true,
      linksColumns: 6,
    });
  });

  function renderNewTabPrefs() {
    if (!config || !config.newTab) return;
    var nt = config.newTab;
    var mode = nt.backgroundMode || "solid";
    ntGradientRow.hidden = mode !== "gradient";
    ntImageRow.hidden = mode !== "image";

    var grad = Number(nt.gradientPreset) || 0;
    ntGradientGrid.querySelectorAll(".gradient-swatch").forEach(function (btn) {
      var on = Number(btn.dataset.gradient) === grad;
      btn.classList.toggle("selected", on);
      btn.setAttribute("aria-checked", on ? "true" : "false");
    });

    var dim = typeof nt.imageDim === "number" ? nt.imageDim : 45;
    ntImageDim.value = String(dim);
    ntImageDimVal.textContent = dim + "%";
    MB.syncRange(ntImageDim);
    ntWallpaperDimOverlay.style.opacity = String(Math.max(0, Math.min(85, dim)) / 100);

    var hasImg = !!nt.hasWallpaper && !!wallpaperUrl;
    ntWallpaperPreview.hidden = !hasImg;
    ntClearImageBtn.hidden = !nt.hasWallpaper;
    if (hasImg) {
      ntWallpaperPreview.style.backgroundImage = 'url("' + wallpaperUrl.replace(/"/g, "") + '")';
    } else {
      ntWallpaperPreview.style.backgroundImage = "";
    }

    if (document.activeElement !== ntGreetingText) {
      ntGreetingText.value = nt.greetingText || "";
    }
    updateNewTabPreview();
  }

  ntGradientGrid.querySelectorAll(".gradient-swatch").forEach(function (btn) {
    btn.addEventListener("click", function () {
      if (!config) return;
      config.newTab.gradientPreset = Number(btn.dataset.gradient) || 0;
      renderNewTabPrefs();
      save(0);
    });
  });

  $("nt-upload-image").addEventListener("click", function () {
    $("nt-image-file").click();
  });

  $("nt-image-file").addEventListener("change", function (e) {
    var file = e.target.files && e.target.files[0];
    e.target.value = "";
    if (!file || !file.type || file.type.indexOf("image/") !== 0) return;
    if (file.size > 2800000) {
      toast(MB.t("settings.migration.importFailed", { error: "Max 2.5 MB" }));
      return;
    }
    var reader = new FileReader();
    reader.onload = function () {
      if (typeof reader.result === "string") {
        MB.send({ cmd: "setNewTabWallpaper", dataUrl: reader.result });
      }
    };
    reader.readAsDataURL(file);
  });

  ntClearImageBtn.addEventListener("click", function () {
    MB.send({ cmd: "clearNewTabWallpaper" });
  });

  ntImageDim.addEventListener("input", function () {
    var v = Number(ntImageDim.value) || 0;
    ntImageDimVal.textContent = v + "%";
    MB.syncRange(ntImageDim);
    ntWallpaperDimOverlay.style.opacity = String(v / 100);
    if (!config) return;
    config.newTab.imageDim = v;
    updateNewTabPreview();
    save(200);
  });

  ntGreetingText.addEventListener("input", function () {
    if (!config) return;
    config.newTab.greetingText = ntGreetingText.value.slice(0, 60);
    updateNewTabPreview();
    clearTimeout(greetingTimer);
    greetingTimer = setTimeout(function () { save(0); }, 350);
  });

  // ------------------------------------------------------------------
  // 4. On Startup (Radio Cards + URL list + OS Autostart)
  // ------------------------------------------------------------------

  var startupPagesPanel = $("startup-pages-panel");
  var startupPagesList = $("startup-pages-list");
  var startupPageInput = $("startup-page-input");
  var startWithOsToggle = $("start-with-os");
  var startWithOsHint = $("start-with-os-hint");

  function renderStartup() {
    if (!config) return;
    var effectiveMode = startupPagesDraftMode ? "pages" : (config.startupBehavior || "restore");
    document.querySelectorAll('#startup-mode-list input[name="startupBehavior"]').forEach(function (el) {
      var on = el.value === effectiveMode;
      el.checked = on;
      var card = el.closest(".radio-card");
      if (card) card.classList.toggle("selected", on);
    });

    startupPagesPanel.hidden = effectiveMode !== "pages";
    startupPagesList.textContent = "";
    var pages = Array.isArray(config.startupPages) ? config.startupPages : [];
    if (!pages.length) {
      var empty = document.createElement("div");
      empty.className = "startup-empty";
      empty.textContent = MB.t("settings.startup.emptyPages");
      startupPagesList.appendChild(empty);
    } else {
      pages.forEach(function (url, idx) {
        var row = document.createElement("div");
        row.className = "startup-page-row";
        var span = document.createElement("span");
        span.className = "startup-page-url";
        span.textContent = url;
        var del = document.createElement("button");
        del.type = "button";
        del.className = "btn ghost danger";
        del.textContent = MB.t("settings.scripts.delete");
        del.addEventListener("click", function () {
          if (!config) return;
          config.startupPages.splice(idx, 1);
          if (config.startupPages.length === 0) {
            startupPagesDraftMode = true;
          }
          renderStartup();
          save(0);
        });
        row.appendChild(span);
        row.appendChild(del);
        startupPagesList.appendChild(row);
      });
    }

    startWithOsToggle.checked = !!autostartEnabled && !autostartBlocked;
    if (startWithOsHint) {
      startWithOsHint.classList.toggle("warn", !!autostartBlocked);
      if (autostartBlocked) {
        var blockedKey = "settings.startup.startWithOsBlocked";
        var blockedText = MB.t(blockedKey);
        if (blockedText !== blockedKey) {
          startWithOsHint.textContent = blockedText;
        } else if (autostartMessage) {
          startWithOsHint.textContent = autostartMessage;
        } else {
          startWithOsHint.textContent = MB.t("settings.startup.startWithOsHint");
        }
      } else {
        startWithOsHint.textContent = MB.t("settings.startup.startWithOsHint");
      }
    }
  }

  document.querySelectorAll('#startup-mode-list input[name="startupBehavior"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
      if (el.value === "pages") {
        config.startupBehavior = "pages";
        config.performance.restoreTabs = false;
        if (!config.startupPages || config.startupPages.length === 0) {
          startupPagesDraftMode = true;
          renderStartup();
          startupPageInput.focus();
          return;
        }
        startupPagesDraftMode = false;
      } else {
        startupPagesDraftMode = false;
        config.startupBehavior = el.value;
        config.performance.restoreTabs = el.value === "restore";
      }
      renderStartup();
      save(0);
    });
  });

  function addStartupPageFromInput() {
    if (!config) return;
    var url = normalizeStartupUrl(startupPageInput.value);
    if (!url) {
      startupPageInput.classList.add("invalid");
      startupPageInput.focus();
      return;
    }
    startupPageInput.classList.remove("invalid");
    startupPageInput.value = "";
    if (!Array.isArray(config.startupPages)) config.startupPages = [];
    if (config.startupPages.indexOf(url) === -1) {
      config.startupPages.push(url);
    }
    config.startupBehavior = "pages";
    config.performance.restoreTabs = false;
    startupPagesDraftMode = false;
    renderStartup();
    save(0);
  }

  $("startup-page-add").addEventListener("click", addStartupPageFromInput);
  startupPageInput.addEventListener("keydown", function (e) {
    if (e.key === "Enter") {
      e.preventDefault();
      addStartupPageFromInput();
    }
  });
  startupPageInput.addEventListener("input", function () {
    startupPageInput.classList.remove("invalid");
  });

  $("startup-use-open").addEventListener("click", function () {
    startupPagesDraftMode = false;
    MB.send({ cmd: "useOpenPagesForStartup" });
  });

  startWithOsToggle.addEventListener("change", function () {
    var want = !!startWithOsToggle.checked;
    MB.send({ cmd: "setAutostart", enabled: want });
  });

  // ------------------------------------------------------------------
  // 5. Performance: Energy Saver & Page Preloading
  // ------------------------------------------------------------------

  var energyModeList = $("energy-mode-list");
  var energyStatusPill = $("energy-status-pill");
  var energyStatusText = $("energy-status-text");

  function effectiveEnergyModes() {
    if (Array.isArray(availableEnergyModes) && availableEnergyModes.length) {
      return availableEnergyModes;
    }
    return powerStatus && powerStatus.hasBattery
      ? ["off", "below20", "onBattery", "always"]
      : ["off", "always"];
  }

  function renderEnergySaver() {
    var currentMode = (config && config.performance && config.performance.energySaver && config.performance.energySaver.mode) || "off";
    var modes = effectiveEnergyModes();
    if (modes.indexOf(currentMode) === -1) {
      currentMode = "off";
    }

    var modesKey = modes.join("|");
    var existingCards = energyModeList.querySelectorAll(".radio-card");
    if (renderedEnergyModesKey === modesKey && existingCards.length === modes.length) {
      existingCards.forEach(function (card, idx) {
        var mode = modes[idx];
        var on = mode === currentMode;
        card.classList.toggle("selected", on);
        var input = card.querySelector('input[type="radio"]');
        if (input && input.checked !== on) input.checked = on;
        var title = card.querySelector(".radio-card-title");
        var labelText = MB.t(ENERGY_MODE_KEYS[mode] || "settings.performance.energyOff");
        if (title && title.textContent !== labelText) title.textContent = labelText;
      });
    } else {
      renderedEnergyModesKey = modesKey;
      energyModeList.textContent = "";
      modes.forEach(function (mode) {
        var label = document.createElement("label");
        label.className = "radio-card" + (mode === currentMode ? " selected" : "");
        label.dataset.mode = mode;

        var input = document.createElement("input");
        input.type = "radio";
        input.name = "performance.energySaver.mode";
        input.value = mode;
        input.checked = mode === currentMode;
        input.addEventListener("change", function () {
          if (!config || !input.checked) return;
          config.performance.energySaver.mode = mode;
          renderEnergySaver();
          save(0);
        });

        var meta = document.createElement("span");
        meta.className = "radio-card-meta";
        var title = document.createElement("span");
        title.className = "radio-card-title";
        title.textContent = MB.t(ENERGY_MODE_KEYS[mode] || "settings.performance.energyOff");
        meta.appendChild(title);

        label.appendChild(input);
        label.appendChild(meta);
        energyModeList.appendChild(label);
      });
    }

    energyStatusPill.classList.toggle("active", !!energySaverActive);
    energyStatusPill.classList.toggle("idle", !energySaverActive);
    var stateWord = MB.t(energySaverActive ? "settings.performance.energyStatusActive" : "settings.performance.energyStatusIdle");
    var powerWord = "";
    if (!powerStatus || !powerStatus.hasBattery) {
      powerWord = MB.t("settings.performance.energyDesktop");
    } else if (powerStatus.onBattery && typeof powerStatus.batteryPercent === "number") {
      powerWord = MB.t("settings.performance.energyBatteryPct", { pct: powerStatus.batteryPercent });
    } else if (!powerStatus.onBattery) {
      powerWord = MB.t("settings.performance.energyPlugged");
      if (typeof powerStatus.batteryPercent === "number") {
        powerWord += " (" + powerStatus.batteryPercent + "%)";
      }
    } else {
      powerWord = MB.t("settings.performance.energyDesktop");
    }
    var statusLabel = stateWord + " · " + powerWord;
    if (energyStatusText.textContent !== statusLabel) {
      energyStatusText.textContent = statusLabel;
    }
  }

  function renderPreload() {
    var mode = (config && config.performance && config.performance.preload && config.performance.preload.mode) || "off";
    document.querySelectorAll('#preload-mode-list input[name="performance.preload.mode"]').forEach(function (el) {
      var on = el.value === mode;
      if (el.checked !== on) el.checked = on;
      var card = el.closest(".radio-card");
      if (card) card.classList.toggle("selected", on);
    });
  }

  document.querySelectorAll('#preload-mode-list input[name="performance.preload.mode"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
      config.performance.preload.mode = el.value;
      renderPreload();
      save(0);
    });
  });

  // ------------------------------------------------------------------
  // Generic bindings & Privacy Profile presets
  // ------------------------------------------------------------------

  function renderPrivacyProfile() {
    if (!config || !config.privacy) return;
    var prof = config.privacy.profile || detectPrivacyProfile(config.privacy);
    document.querySelectorAll('input[type="radio"][name="privacy.profile"]').forEach(function (el) {
      el.checked = el.value === prof;
    });
  }

  document.querySelectorAll("[data-bind]").forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config) return;
      var path = el.dataset.bind;
      var value;
      if (el.type === "checkbox") {
        value = el.checked;
      } else if (el.dataset.type === "number") {
        value = Number(el.value);
      } else {
        value = el.value;
      }
      setPath(config, path, value);

      if (path === "appearance.toolbarButtons.home") {
        config.appearance.showHomeButton = !!value;
      } else if (path === "appearance.toolbarButtons.sleepIndicator") {
        config.appearance.showMemoryIndicator = !!value;
      } else if (path === "adblock.enabled") {
        config.privacy.adBlocker = !!value;
        config.privacy.profile = detectPrivacyProfile(config.privacy);
        renderPrivacyProfile();
      } else if (path.indexOf("privacy.") === 0 && PRIVACY_KEYS.indexOf(path.slice(8)) !== -1) {
        config.privacy.profile = detectPrivacyProfile(config.privacy);
        renderPrivacyProfile();
      }

      if (path.indexOf("appearance.") === 0) {
        applyLocalAppearance();
        updateNewTabPreview();
      } else if (path.indexOf("newTab.") === 0) {
        updateNewTabPreview();
      }
      renderDependencies();
      save();
    });
  });

  document.querySelectorAll('.segmented input[type="radio"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
      if (el.name === "imp-dup") return;
      if (el.name === "privacy.profile") {
        if (el.value === "standard") {
          applyPrivacyPreset(STANDARD_PRIVACY, "standard");
          renderBindings();
        } else if (el.value === "strict") {
          applyPrivacyPreset(STRICT_PRIVACY, "strict");
          renderBindings();
        } else {
          if (!config.privacy) config.privacy = {};
          config.privacy.profile = "custom";
        }
        save();
        return;
      }
      var val = el.dataset.type === "number" ? Number(el.value) : el.value;
      setPath(config, el.name, val);
      if (el.name === "appearance.bookmarksBarMode") {
        config.appearance.showBookmarksBar = val === "always";
      } else if (el.name === "appearance.customTheme.borderIntensity") {
        config.appearance.borderIntensity = val;
      } else if (el.name === "appearance.borderIntensity" && config.appearance.theme === "custom") {
        config.appearance.customTheme.borderIntensity = val;
        renderCustomTheme();
      } else if (el.name === "newTab.backgroundMode" || el.name.indexOf("newTab.") === 0) {
        renderNewTabPrefs();
      }
      if (el.name.indexOf("appearance.") === 0) {
        applyLocalAppearance();
        if (el.name === "appearance.borderIntensity" || el.name === "appearance.customTheme.borderIntensity") {
          renderCustomTheme();
        }
        updateNewTabPreview();
      }
      save();
    });
  });

  function renderBindings() {
    if (!config) return;
    document.querySelectorAll("[data-bind]").forEach(function (el) {
      var value = getPath(config, el.dataset.bind);
      if (el.type === "checkbox") el.checked = !!value;
      else if (value != null) el.value = String(value);
    });
    document.querySelectorAll('.segmented input[type="radio"]').forEach(function (el) {
      if (el.name === "privacy.profile" || el.name === "imp-dup") return;
      var cur = getPath(config, el.name);
      el.checked = el.dataset.type === "number" ? Number(cur) === Number(el.value) : cur === el.value;
    });
    renderPrivacyProfile();
    renderDependencies();
  }

  function renderDependencies() {
    if (!config) return;
    document.querySelectorAll("[data-requires]").forEach(function (row) {
      var on = !!getPath(config, row.dataset.requires);
      row.classList.toggle("disabled", !on);
      row.querySelectorAll("input, select").forEach(function (c) { c.disabled = !on; });
    });
  }

  // ------------------------------------------------------------------
  // 6. Privacy: AdBlock, Search Engine, Clear Data, Danger Zone
  // ------------------------------------------------------------------

  var adblockRulesInput = $("adblock-custom-rules");
  var adblockUpdateBtn = $("update-adblock-lists");
  var adblockUpdateStatus = $("adblock-update-status");
  var adblockRuleCountEl = $("adblock-rule-count");
  var adblockSourcesWrap = $("adblock-sources-wrap");
  var adblockSourcesList = $("adblock-sources-list");

  function renderAdblockTier() {
    var tier = (config && config.adblock && config.adblock.tier) || "standard";
    document.querySelectorAll('#adblock-tier-grid input[name="adblock.tier"]').forEach(function (el) {
      var on = el.value === tier;
      if (el.checked !== on) el.checked = on;
      var card = el.closest(".tier-card");
      if (card) card.classList.toggle("selected", on);
    });

    if (adblockRuleCountEl) {
      if (adblockRuleCount > 0) {
        var countStr = typeof adblockRuleCount.toLocaleString === "function"
          ? adblockRuleCount.toLocaleString((MB.meta && MB.meta.language) || undefined)
          : String(adblockRuleCount);
        var nextText = MB.t("settings.adblock.ruleCount", { count: countStr });
        if (adblockRuleCountEl.textContent !== nextText) adblockRuleCountEl.textContent = nextText;
        adblockRuleCountEl.hidden = false;
      } else {
        adblockRuleCountEl.hidden = true;
      }
    }

    if (adblockSourcesWrap && adblockSourcesList) {
      adblockSourcesList.textContent = "";
      if (Array.isArray(adblockSources) && adblockSources.length) {
        adblockSources.forEach(function (src) {
          var label = typeof src === "string" ? src : (src && (src.name || src.label || src.id)) || "";
          if (!label) return;
          var pill = document.createElement("span");
          pill.className = "adblock-source-pill";
          pill.textContent = label;
          adblockSourcesList.appendChild(pill);
        });
        adblockSourcesWrap.hidden = adblockSourcesList.childNodes.length === 0;
      } else {
        adblockSourcesWrap.hidden = true;
      }
    }
  }

  document.querySelectorAll('#adblock-tier-grid input[name="adblock.tier"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
      clearSectionEnterAnims();
      config.adblock.tier = el.value;
      renderAdblockTier();
      save(0);
    });
  });

  adblockRulesInput.addEventListener("input", function () {
    if (!config) return;
    clearTimeout(customRulesTimer);
    customRulesTimer = setTimeout(function () {
      config.adblock.customRules = adblockRulesInput.value;
      save(0);
    }, 400);
  });

  function renderAdblockUpdateStatus() {
    adblockUpdateBtn.disabled = adblockUpdateState === "updating";
    if (adblockUpdateState === "idle") {
      adblockUpdateStatus.hidden = true;
      return;
    }
    adblockUpdateStatus.hidden = false;
    if (adblockUpdateState === "updating") {
      adblockUpdateStatus.className = "hint";
      adblockUpdateStatus.textContent = MB.t("settings.adblock.updating");
    } else if (adblockUpdateState === "updated") {
      adblockUpdateStatus.className = "hint ok";
      adblockUpdateStatus.textContent = MB.t("settings.adblock.updated");
    } else if (adblockUpdateState === "upToDate") {
      adblockUpdateStatus.className = "hint";
      adblockUpdateStatus.textContent = MB.t("settings.adblock.upToDate");
    } else {
      adblockUpdateStatus.className = "hint error";
      adblockUpdateStatus.textContent = MB.t("settings.adblock.updateError");
    }
  }

  adblockUpdateBtn.addEventListener("click", function () {
    adblockUpdateState = "updating";
    renderAdblockUpdateStatus();
    MB.send({ cmd: "updateAdblockLists" });
  });

  function renderAdblockCustomRules() {
    if (!config || !config.adblock) return;
    if (document.activeElement !== adblockRulesInput) {
      adblockRulesInput.value = config.adblock.customRules || "";
    }
  }

  var engine = $("engine");
  var customUrl = $("custom-url");
  var customHint = $("custom-hint");

  function setCustomError(on) {
    customUrlError = !!on;
    customUrl.classList.toggle("invalid", customUrlError);
    customHint.classList.toggle("error", customUrlError);
    customHint.textContent = MB.t(customUrlError ? "settings.privacy.customUrlInvalid" : "settings.privacy.customUrlHint");
  }

  engine.addEventListener("change", function () {
    if (!config) return;
    $("custom-engine").hidden = engine.value !== "custom";
    if (engine.value === "custom") {
      if (isValidTemplate(customUrl.value)) {
        config.search.engine = "custom";
        config.search.customUrl = customUrl.value.trim();
        save();
      } else {
        customUrl.focus();
      }
      return;
    }
    config.search.engine = engine.value;
    save();
  });

  function commitCustom() {
    if (!config) return;
    var value = customUrl.value.trim();
    if (!isValidTemplate(value)) {
      setCustomError(value.length > 0);
      return;
    }
    setCustomError(false);
    config.search.engine = "custom";
    config.search.customUrl = value;
    save();
  }

  customUrl.addEventListener("change", commitCustom);
  customUrl.addEventListener("keydown", function (e) {
    if (e.key === "Enter") commitCustom();
  });
  customUrl.addEventListener("input", function () { setCustomError(false); });

  function renderSearch() {
    var focused = document.activeElement === customUrl || document.activeElement === engine;
    if (!focused && config && config.search) {
      engine.value = config.search.engine;
      customUrl.value = config.search.customUrl || "";
      $("custom-engine").hidden = config.search.engine !== "custom";
    }
  }

  $("sleep-now").addEventListener("click", function () {
    MB.send({ cmd: "sleepInactiveTabs" });
  });

  var clearHint = $("clear-hint");
  var clearRange = $("clear-range");

  function clearSelection() {
    var what = {
      history: false,
      cache: false,
      cookies: false,
      downloads: false,
      favicons: false,
      sitePrefs: false,
    };
    var labels = [];
    $("clear-kinds").querySelectorAll("input").forEach(function (c) {
      what[c.value] = c.checked;
      if (c.checked && CLEAR_LABEL_KEYS[c.value]) {
        labels.push(MB.t(CLEAR_LABEL_KEYS[c.value]));
      }
    });
    return labels.length ? { what: what, labels: labels } : null;
  }

  function setClearError(on) {
    clearError = !!on;
    clearHint.classList.toggle("error", clearError);
    clearHint.textContent = MB.t(clearError ? "settings.privacy.clearNothing" : "settings.privacy.clearDataHint");
  }

  $("clear-kinds").addEventListener("change", function () { setClearError(false); });

  $("clear-data").addEventListener("click", function () {
    var sel = clearSelection();
    if (!sel) {
      setClearError(true);
      return;
    }
    var range = clearRange.value || "all";
    var rangeLabel = MB.t("settings.privacy.ranges." + range);
    openModal({
      mode: "checkbox",
      title: MB.t("modal.clearTitle"),
      desc: MB.t("modal.clearSummary", { range: rangeLabel }),
      items: sel.labels,
      ackLabel: MB.t("modal.clearAcknowledge"),
      confirmLabel: MB.t("modal.clearFinalButton"),
      onConfirm: function () {
        MB.send({
          cmd: "clearBrowsingData",
          history: sel.what.history,
          cache: sel.what.cache,
          cookies: sel.what.cookies,
          downloads: sel.what.downloads,
          favicons: sel.what.favicons,
          sitePrefs: sel.what.sitePrefs,
          range: range,
        });
      },
    });
  });

  $("delete-all-bookmarks").addEventListener("click", function () {
    var word = MB.t("modal.confirmWordDelete");
    openModal({
      mode: "type",
      title: MB.t("modal.dangerTitleBookmarks"),
      desc: MB.t("modal.dangerDescBookmarks"),
      word: word,
      confirmLabel: MB.t("modal.confirmAction"),
      onConfirm: function () {
        MB.send({ cmd: "deleteAllBookmarks", confirm: "DELETE" });
      },
    });
  });

  $("factory-reset").addEventListener("click", function () {
    var word = MB.t("modal.confirmWordReset");
    openModal({
      mode: "type",
      title: MB.t("modal.dangerTitleFactory"),
      desc: MB.t("modal.dangerDescFactory"),
      word: word,
      confirmLabel: MB.t("modal.confirmAction"),
      onConfirm: function () {
        MB.send({ cmd: "factoryReset", confirm: "RESET" });
      },
    });
  });

  function renderPausedSites() {
    var listEl = $("paused-sites");
    listEl.textContent = "";
    var sites = (config && config.privacy && config.privacy.pausedSites) || [];
    if (!sites.length) {
      var none = document.createElement("li");
      none.className = "chips-empty";
      none.textContent = MB.t("settings.adblock.noAllowedSites");
      listEl.appendChild(none);
      return;
    }
    sites.forEach(function (host) {
      var li = document.createElement("li");
      li.className = "chip";
      var name = document.createElement("span");
      name.textContent = host;
      var resume = document.createElement("button");
      resume.type = "button";
      resume.className = "chip-action";
      resume.textContent = MB.t("settings.privacy.resume");
      resume.addEventListener("click", function () {
        if (!config) return;
        config.privacy.pausedSites = config.privacy.pausedSites.filter(function (h) { return h !== host; });
        if (config.privacy.siteExceptions && config.privacy.siteExceptions[host]) {
          config.privacy.siteExceptions[host].pauseAdblock = false;
        }
        renderPausedSites();
        save(0);
      });
      li.appendChild(name);
      li.appendChild(resume);
      listEl.appendChild(li);
    });
  }

  // ------------------------------------------------------------------
  // 7. Autofill & Vault (Lazy-loaded)
  // ------------------------------------------------------------------

  function renderClipboardOptions() {
    $("clip-opt-0").textContent = MB.t("settings.autofill.clipboardNever");
    $("clip-opt-15").textContent = MB.t("settings.autofill.clipboardSecs", { n: 15 });
    $("clip-opt-30").textContent = MB.t("settings.autofill.clipboardSecs", { n: 30 });
    $("clip-opt-60").textContent = MB.t("settings.autofill.clipboardSecs", { n: 60 });
  }
  renderClipboardOptions();

  $("vault-open-dedicated").addEventListener("click", function () {
    MB.send({ cmd: "openPage", page: "passwords" });
  });

  function setVaultTab(tab) {
    activeVaultTab = tab;
    document.querySelectorAll("#vault-subtabs .subtab").forEach(function (btn) {
      var on = btn.dataset.vaultTab === tab;
      btn.classList.toggle("active", on);
      btn.setAttribute("aria-selected", on ? "true" : "false");
    });
    ["passwords", "payments", "contacts", "documents", "rules"].forEach(function (name) {
      var pane = $("vault-pane-" + name);
      if (pane) pane.hidden = name !== tab;
    });
  }

  document.querySelectorAll("#vault-subtabs .subtab").forEach(function (btn) {
    btn.addEventListener("click", function () {
      setVaultTab(btn.dataset.vaultTab);
    });
  });

  function copySecretWithFeedback(btn, text) {
    if (!text) return;
    MB.send({ cmd: "copySecret", text: text });
    if (btn) {
      btn.textContent = MB.t("settings.autofill.copied");
      clearTimeout(btn._copyTimer);
      btn._copyTimer = setTimeout(function () {
        btn.textContent = MB.t("settings.autofill.copy");
      }, 1400);
    }
  }

  function renderVaultCounts() {
    $("vault-count-passwords").textContent = String(vaultCounts.passwords != null ? vaultCounts.passwords : vaultPasswords.length);
    $("vault-count-payments").textContent = String(vaultCounts.payments != null ? vaultCounts.payments : vaultPayments.length);
    $("vault-count-contacts").textContent = String(vaultCounts.contacts != null ? vaultCounts.contacts : vaultContacts.length);
    $("vault-count-documents").textContent = String(vaultCounts.documents != null ? vaultCounts.documents : vaultDocuments.length);
  }

  function renderVaultPrivateState() {
    $("vault-private-notice").hidden = !isPrivate;
    [
      "vp-add-btn",
      "vp-import-csv",
      "vp-export-csv",
      "vp-clear-all",
      "vpay-add-btn",
      "vcon-add-btn",
      "vdoc-add-btn",
      "vault-wipe-all",
    ].forEach(function (id) {
      var btn = $(id);
      if (btn) btn.disabled = isPrivate;
    });
  }

  function renderVaultEmpty(container, key) {
    var empty = document.createElement("div");
    empty.className = "empty-card";
    empty.textContent = MB.t(key);
    container.appendChild(empty);
  }

  // --- Vault: Passwords ---
  var vpSearch = $("vp-search");
  var vpForm = $("vp-form");
  var vpOrigin = $("vp-origin");
  var vpUsername = $("vp-username");
  var vpPassword = $("vp-password");
  var vpPasswordToggle = $("vp-password-toggle");
  var vpNote = $("vp-note");

  function openPasswordForm(entry) {
    editingPasswordId = entry ? entry.id : 0;
    vpOrigin.value = entry ? (entry.origin || "") : "";
    vpUsername.value = entry ? (entry.username || "") : "";
    vpPassword.value = entry ? (entry.password || "") : "";
    vpPassword.type = "password";
    vpPasswordToggle.textContent = MB.t("settings.autofill.reveal");
    vpNote.value = entry ? (entry.note || "") : "";
    vpOrigin.classList.remove("invalid");
    vpForm.hidden = false;
    vpOrigin.focus();
  }

  function closePasswordForm() {
    editingPasswordId = 0;
    vpForm.hidden = true;
    vpPassword.value = "";
  }

  $("vp-add-btn").addEventListener("click", function () { openPasswordForm(null); });
  $("vp-cancel").addEventListener("click", closePasswordForm);
  vpPasswordToggle.addEventListener("click", function () {
    var show = vpPassword.type === "password";
    vpPassword.type = show ? "text" : "password";
    vpPasswordToggle.textContent = MB.t(show ? "settings.autofill.hide" : "settings.autofill.reveal");
  });
  vpOrigin.addEventListener("input", function () { vpOrigin.classList.remove("invalid"); });

  $("vp-save").addEventListener("click", function () {
    var rawOrigin = vpOrigin.value.trim();
    if (!rawOrigin) {
      vpOrigin.classList.add("invalid");
      vpOrigin.focus();
      return;
    }
    var origin = /^https?:\/\//i.test(rawOrigin) ? rawOrigin : ("https://" + rawOrigin);
    MB.send({
      cmd: "vaultSavePassword",
      entry: {
        id: editingPasswordId,
        origin: origin,
        username: vpUsername.value.trim(),
        password: vpPassword.value,
        note: vpNote.value.trim(),
        createdAt: 0,
        updatedAt: 0,
      },
    });
  });

  vpSearch.addEventListener("input", renderVaultPasswords);

  function renderVaultPasswords() {
    var list = $("vp-list");
    list.textContent = "";
    var q = (vpSearch.value || "").trim().toLowerCase();
    var filtered = vaultPasswords.filter(function (item) {
      if (!q) return true;
      return (item.origin || "").toLowerCase().indexOf(q) !== -1 ||
        (item.username || "").toLowerCase().indexOf(q) !== -1 ||
        (item.note || "").toLowerCase().indexOf(q) !== -1;
    });

    if (!filtered.length) {
      renderVaultEmpty(list, "settings.autofill.emptyPasswords");
      return;
    }

    filtered.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "vault-row";

      var main = document.createElement("div");
      main.className = "vault-row-main";

      var icon = document.createElement("span");
      icon.className = "site-icon";
      icon.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(item.origin) || item.origin || "")));
      var mono = document.createElement("span");
      mono.className = "mono";
      mono.textContent = MB.monogram(item.origin, item.origin);
      icon.appendChild(mono);

      var info = document.createElement("div");
      info.className = "vault-row-info";

      var title = document.createElement("div");
      title.className = "vault-row-title";
      title.textContent = MB.hostOf(item.origin) || item.origin || "";
      title.title = item.origin || "";

      var sub = document.createElement("div");
      sub.className = "vault-row-sub";
      sub.textContent = item.username || "";

      var isShown = !!revealedPasswordIds[item.id];
      var secret = document.createElement("div");
      secret.className = "vault-secret" + (isShown ? " revealed" : "");
      secret.textContent = isShown ? (item.password || "") : "••••••••••••";

      info.appendChild(title);
      if (item.username) info.appendChild(sub);
      info.appendChild(secret);
      if (item.note) {
        var note = document.createElement("div");
        note.className = "vault-row-note";
        note.textContent = item.note;
        info.appendChild(note);
      }

      main.appendChild(icon);
      main.appendChild(info);

      var actions = document.createElement("div");
      actions.className = "vault-actions";

      var revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn ghost";
      revBtn.textContent = MB.t(isShown ? "settings.autofill.hide" : "settings.autofill.reveal");
      revBtn.addEventListener("click", function () {
        revealedPasswordIds[item.id] = !revealedPasswordIds[item.id];
        renderVaultPasswords();
      });

      var copyBtn = document.createElement("button");
      copyBtn.type = "button";
      copyBtn.className = "btn";
      copyBtn.textContent = MB.t("settings.autofill.copy");
      copyBtn.addEventListener("click", function () {
        copySecretWithFeedback(copyBtn, item.password || "");
      });

      var editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn ghost";
      editBtn.textContent = MB.t("settings.autofill.edit");
      editBtn.disabled = isPrivate;
      editBtn.addEventListener("click", function () { openPasswordForm(item); });

      var delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn ghost danger";
      delBtn.textContent = MB.t("settings.autofill.delete");
      delBtn.disabled = isPrivate;
      delBtn.addEventListener("click", function () {
        MB.send({ cmd: "vaultDeletePassword", id: item.id });
      });

      actions.appendChild(revBtn);
      actions.appendChild(copyBtn);
      actions.appendChild(editBtn);
      actions.appendChild(delBtn);

      row.appendChild(main);
      row.appendChild(actions);
      list.appendChild(row);
    });
  }

  $("vp-import-csv").addEventListener("click", function () {
    $("vp-import-csv-file").click();
  });

  $("vp-import-csv-file").addEventListener("change", function (e) {
    var file = e.target.files && e.target.files[0];
    e.target.value = "";
    if (!file) return;
    var reader = new FileReader();
    reader.onload = function () {
      if (typeof reader.result === "string") {
        MB.send({ cmd: "vaultImportPasswordsCsv", csv: reader.result });
      }
    };
    reader.readAsText(file);
  });

  $("vp-export-csv").addEventListener("click", function () {
    openModal({
      mode: "checkbox",
      tone: "primary",
      title: MB.t("settings.autofill.exportCsv"),
      desc: MB.t("settings.autofill.exportCsvWarning"),
      ackLabel: MB.t("modal.clearAcknowledge"),
      confirmLabel: MB.t("settings.autofill.exportCsv"),
      onConfirm: function () {
        MB.send({ cmd: "vaultExportPasswordsCsv" });
      },
    });
  });

  $("vp-clear-all").addEventListener("click", function () {
    var word = MB.t("modal.confirmWordDelete");
    openModal({
      mode: "type",
      title: MB.t("settings.autofill.clearPasswords"),
      desc: MB.t("settings.autofill.subtitle"),
      word: word,
      confirmLabel: MB.t("modal.confirmAction"),
      onConfirm: function () {
        MB.send({ cmd: "vaultClearPasswords", confirm: "DELETE" });
      },
    });
  });

  // --- Vault: Payment methods ---
  var vpaySearch = $("vpay-search");
  var vpayForm = $("vpay-form");
  var vpayNickname = $("vpay-nickname");
  var vpayHolder = $("vpay-holder");
  var vpayNumber = $("vpay-number");
  var vpayExpiry = $("vpay-expiry");

  function formatExpiry(m, y) {
    if (!m || !y) return "";
    var mm = m < 10 ? ("0" + m) : String(m);
    var yy = String(y).slice(-2);
    return mm + "/" + yy;
  }

  function parseExpiry(raw) {
    var m = /^(\d{1,2})\s*\/\s*(\d{2,4})$/.exec((raw || "").trim());
    if (!m) return { month: 0, year: 0 };
    var month = Math.max(1, Math.min(12, parseInt(m[1], 10) || 1));
    var year = parseInt(m[2], 10) || 0;
    if (year > 0 && year < 100) year += 2000;
    return { month: month, year: year };
  }

  function openPaymentForm(entry) {
    editingPaymentId = entry ? entry.id : 0;
    vpayNickname.value = entry ? (entry.nickname || "") : "";
    vpayHolder.value = entry ? (entry.cardholder || "") : "";
    vpayNumber.value = entry ? (entry.number || "") : "";
    vpayExpiry.value = entry ? formatExpiry(entry.expMonth, entry.expYear) : "";
    vpayNumber.classList.remove("invalid");
    vpayForm.hidden = false;
    vpayNickname.focus();
  }

  function closePaymentForm() {
    editingPaymentId = 0;
    vpayForm.hidden = true;
    vpayNumber.value = "";
  }

  $("vpay-add-btn").addEventListener("click", function () { openPaymentForm(null); });
  $("vpay-cancel").addEventListener("click", closePaymentForm);
  vpayNumber.addEventListener("input", function () { vpayNumber.classList.remove("invalid"); });

  $("vpay-save").addEventListener("click", function () {
    var digits = vpayNumber.value.replace(/\D+/g, "");
    if (digits.length < 4) {
      vpayNumber.classList.add("invalid");
      vpayNumber.focus();
      return;
    }
    var exp = parseExpiry(vpayExpiry.value);
    MB.send({
      cmd: "vaultSavePayment",
      entry: {
        id: editingPaymentId,
        nickname: vpayNickname.value.trim(),
        cardholder: vpayHolder.value.trim(),
        brand: "",
        last4: digits.slice(-4),
        number: digits,
        expMonth: exp.month,
        expYear: exp.year,
        createdAt: 0,
      },
    });
  });

  vpaySearch.addEventListener("input", renderVaultPayments);

  function renderVaultPayments() {
    var list = $("vpay-list");
    list.textContent = "";
    var q = (vpaySearch.value || "").trim().toLowerCase();
    var filtered = vaultPayments.filter(function (item) {
      if (!q) return true;
      return (item.nickname || "").toLowerCase().indexOf(q) !== -1 ||
        (item.cardholder || "").toLowerCase().indexOf(q) !== -1 ||
        (item.brand || "").toLowerCase().indexOf(q) !== -1 ||
        (item.last4 || "").indexOf(q) !== -1;
    });

    if (!filtered.length) {
      renderVaultEmpty(list, "settings.autofill.emptyPayments");
      return;
    }

    filtered.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "vault-row";

      var info = document.createElement("div");
      info.className = "vault-row-info";

      var titleLine = document.createElement("div");
      titleLine.className = "vault-row-title-line";
      if (item.brand) {
        var badge = document.createElement("span");
        badge.className = "vault-brand-badge";
        badge.textContent = item.brand;
        titleLine.appendChild(badge);
      }
      var title = document.createElement("span");
      title.className = "vault-row-title";
      title.textContent = item.nickname || item.cardholder || ("•••• " + (item.last4 || ""));
      titleLine.appendChild(title);

      var masked = "•••• " + (item.last4 || "");
      var expStr = formatExpiry(item.expMonth, item.expYear);
      var subParts = [masked];
      if (item.cardholder && item.nickname) subParts.push(item.cardholder);
      if (expStr) subParts.push(expStr);

      var sub = document.createElement("div");
      sub.className = "vault-row-sub";
      sub.textContent = subParts.join(" · ");

      info.appendChild(titleLine);
      info.appendChild(sub);

      var actions = document.createElement("div");
      actions.className = "vault-actions";

      if (item.number) {
        var copyBtn = document.createElement("button");
        copyBtn.type = "button";
        copyBtn.className = "btn";
        copyBtn.textContent = MB.t("settings.autofill.copy");
        copyBtn.addEventListener("click", function () {
          copySecretWithFeedback(copyBtn, item.number);
        });
        actions.appendChild(copyBtn);
      }

      var editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn ghost";
      editBtn.textContent = MB.t("settings.autofill.edit");
      editBtn.disabled = isPrivate;
      editBtn.addEventListener("click", function () { openPaymentForm(item); });

      var delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn ghost danger";
      delBtn.textContent = MB.t("settings.autofill.delete");
      delBtn.disabled = isPrivate;
      delBtn.addEventListener("click", function () {
        MB.send({ cmd: "vaultDeletePayment", id: item.id });
      });

      actions.appendChild(editBtn);
      actions.appendChild(delBtn);

      row.appendChild(info);
      row.appendChild(actions);
      list.appendChild(row);
    });
  }

  // --- Vault: Contacts ---
  var vconSearch = $("vcon-search");
  var vconForm = $("vcon-form");
  var vconLabel = $("vcon-label");
  var vconFullname = $("vcon-fullname");
  var vconEmail = $("vcon-email");
  var vconPhone = $("vcon-phone");
  var vconStreet = $("vcon-street");
  var vconCity = $("vcon-city");
  var vconPostal = $("vcon-postal");
  var vconCountry = $("vcon-country");

  function openContactForm(entry) {
    editingContactId = entry ? entry.id : 0;
    vconLabel.value = entry ? (entry.label || "") : "";
    vconFullname.value = entry ? (entry.fullName || "") : "";
    vconEmail.value = entry ? (entry.email || "") : "";
    vconPhone.value = entry ? (entry.phone || "") : "";
    vconStreet.value = entry ? (entry.street || "") : "";
    vconCity.value = entry ? (entry.city || "") : "";
    vconPostal.value = entry ? (entry.postalCode || "") : "";
    vconCountry.value = entry ? (entry.country || "") : "";
    vconFullname.classList.remove("invalid");
    vconForm.hidden = false;
    vconLabel.focus();
  }

  function closeContactForm() {
    editingContactId = 0;
    vconForm.hidden = true;
  }

  $("vcon-add-btn").addEventListener("click", function () { openContactForm(null); });
  $("vcon-cancel").addEventListener("click", closeContactForm);
  vconFullname.addEventListener("input", function () { vconFullname.classList.remove("invalid"); });

  $("vcon-save").addEventListener("click", function () {
    var full = vconFullname.value.trim();
    var lbl = vconLabel.value.trim();
    if (!full && !lbl && !vconEmail.value.trim()) {
      vconFullname.classList.add("invalid");
      vconFullname.focus();
      return;
    }
    MB.send({
      cmd: "vaultSaveContact",
      entry: {
        id: editingContactId,
        label: lbl,
        fullName: full,
        email: vconEmail.value.trim(),
        phone: vconPhone.value.trim(),
        street: vconStreet.value.trim(),
        city: vconCity.value.trim(),
        postalCode: vconPostal.value.trim(),
        country: vconCountry.value.trim(),
        createdAt: 0,
      },
    });
  });

  vconSearch.addEventListener("input", renderVaultContacts);

  function renderVaultContacts() {
    var list = $("vcon-list");
    list.textContent = "";
    var q = (vconSearch.value || "").trim().toLowerCase();
    var filtered = vaultContacts.filter(function (item) {
      if (!q) return true;
      var hay = [item.label, item.fullName, item.email, item.phone, item.street, item.city, item.country].join(" ").toLowerCase();
      return hay.indexOf(q) !== -1;
    });

    if (!filtered.length) {
      renderVaultEmpty(list, "settings.autofill.emptyContacts");
      return;
    }

    filtered.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "vault-row";

      var info = document.createElement("div");
      info.className = "vault-row-info";

      var title = document.createElement("div");
      title.className = "vault-row-title";
      title.textContent = item.label ? (item.label + (item.fullName ? " · " + item.fullName : "")) : (item.fullName || item.email || "");

      var line1 = [item.email, item.phone].filter(Boolean).join(" · ");
      var line2 = [item.street, item.city, item.postalCode, item.country].filter(Boolean).join(", ");

      info.appendChild(title);
      if (line1) {
        var sub = document.createElement("div");
        sub.className = "vault-row-sub";
        sub.textContent = line1;
        info.appendChild(sub);
      }
      if (line2) {
        var note = document.createElement("div");
        note.className = "vault-row-note";
        note.textContent = line2;
        info.appendChild(note);
      }

      var actions = document.createElement("div");
      actions.className = "vault-actions";

      var editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn ghost";
      editBtn.textContent = MB.t("settings.autofill.edit");
      editBtn.disabled = isPrivate;
      editBtn.addEventListener("click", function () { openContactForm(item); });

      var delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn ghost danger";
      delBtn.textContent = MB.t("settings.autofill.delete");
      delBtn.disabled = isPrivate;
      delBtn.addEventListener("click", function () {
        MB.send({ cmd: "vaultDeleteContact", id: item.id });
      });

      actions.appendChild(editBtn);
      actions.appendChild(delBtn);

      row.appendChild(info);
      row.appendChild(actions);
      list.appendChild(row);
    });
  }

  // --- Vault: Documents & travel ---
  var vdocSearch = $("vdoc-search");
  var vdocForm = $("vdoc-form");
  var vdocLabel = $("vdoc-label");
  var vdocType = $("vdoc-type");
  var vdocNumber = $("vdoc-number");
  var vdocCountry = $("vdoc-country");
  var vdocIssued = $("vdoc-issued");
  var vdocExpires = $("vdoc-expires");
  var vdocNotes = $("vdoc-notes");

  function openDocumentForm(entry) {
    editingDocumentId = entry ? entry.id : 0;
    vdocLabel.value = entry ? (entry.label || "") : "";
    vdocType.value = entry ? (entry.docType || "") : "";
    vdocNumber.value = entry ? (entry.number || "") : "";
    vdocCountry.value = entry ? (entry.country || "") : "";
    vdocIssued.value = entry ? (entry.issuedAt || "") : "";
    vdocExpires.value = entry ? (entry.expiresAt || "") : "";
    vdocNotes.value = entry ? (entry.notes || "") : "";
    vdocLabel.classList.remove("invalid");
    vdocForm.hidden = false;
    vdocLabel.focus();
  }

  function closeDocumentForm() {
    editingDocumentId = 0;
    vdocForm.hidden = true;
    vdocNumber.value = "";
  }

  $("vdoc-add-btn").addEventListener("click", function () { openDocumentForm(null); });
  $("vdoc-cancel").addEventListener("click", closeDocumentForm);
  vdocLabel.addEventListener("input", function () { vdocLabel.classList.remove("invalid"); });

  $("vdoc-save").addEventListener("click", function () {
    var lbl = vdocLabel.value.trim();
    if (!lbl && !vdocNumber.value.trim()) {
      vdocLabel.classList.add("invalid");
      vdocLabel.focus();
      return;
    }
    MB.send({
      cmd: "vaultSaveDocument",
      entry: {
        id: editingDocumentId,
        label: lbl || vdocType.value.trim(),
        docType: vdocType.value.trim(),
        number: vdocNumber.value.trim(),
        country: vdocCountry.value.trim(),
        issuedAt: vdocIssued.value.trim(),
        expiresAt: vdocExpires.value.trim(),
        notes: vdocNotes.value.trim(),
        createdAt: 0,
      },
    });
  });

  vdocSearch.addEventListener("input", renderVaultDocuments);

  function renderVaultDocuments() {
    var list = $("vdoc-list");
    list.textContent = "";
    var q = (vdocSearch.value || "").trim().toLowerCase();
    var filtered = vaultDocuments.filter(function (item) {
      if (!q) return true;
      var hay = [item.label, item.docType, item.country, item.notes].join(" ").toLowerCase();
      return hay.indexOf(q) !== -1;
    });

    if (!filtered.length) {
      renderVaultEmpty(list, "settings.autofill.emptyDocuments");
      return;
    }

    filtered.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "vault-row";

      var info = document.createElement("div");
      info.className = "vault-row-info";

      var titleLine = document.createElement("div");
      titleLine.className = "vault-row-title-line";
      if (item.docType) {
        var badge = document.createElement("span");
        badge.className = "vault-brand-badge";
        badge.textContent = item.docType;
        titleLine.appendChild(badge);
      }
      var title = document.createElement("span");
      title.className = "vault-row-title";
      title.textContent = item.label || item.docType || "";
      titleLine.appendChild(title);

      var isShown = !!revealedDocumentIds[item.id];
      var secret = document.createElement("div");
      secret.className = "vault-secret" + (isShown ? " revealed" : "");
      secret.textContent = isShown ? (item.number || "") : "••••••••••";

      var metaParts = [item.country, item.issuedAt, item.expiresAt].filter(Boolean);
      info.appendChild(titleLine);
      if (item.number) info.appendChild(secret);
      if (metaParts.length) {
        var sub = document.createElement("div");
        sub.className = "vault-row-sub";
        sub.textContent = metaParts.join(" · ");
        info.appendChild(sub);
      }
      if (item.notes) {
        var note = document.createElement("div");
        note.className = "vault-row-note";
        note.textContent = item.notes;
        info.appendChild(note);
      }

      var actions = document.createElement("div");
      actions.className = "vault-actions";

      if (item.number) {
        var revBtn = document.createElement("button");
        revBtn.type = "button";
        revBtn.className = "btn ghost";
        revBtn.textContent = MB.t(isShown ? "settings.autofill.hide" : "settings.autofill.reveal");
        revBtn.addEventListener("click", function () {
          revealedDocumentIds[item.id] = !revealedDocumentIds[item.id];
          renderVaultDocuments();
        });

        var copyBtn = document.createElement("button");
        copyBtn.type = "button";
        copyBtn.className = "btn";
        copyBtn.textContent = MB.t("settings.autofill.copy");
        copyBtn.addEventListener("click", function () {
          copySecretWithFeedback(copyBtn, item.number);
        });

        actions.appendChild(revBtn);
        actions.appendChild(copyBtn);
      }

      var editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn ghost";
      editBtn.textContent = MB.t("settings.autofill.edit");
      editBtn.disabled = isPrivate;
      editBtn.addEventListener("click", function () { openDocumentForm(item); });

      var delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn ghost danger";
      delBtn.textContent = MB.t("settings.autofill.delete");
      delBtn.disabled = isPrivate;
      delBtn.addEventListener("click", function () {
        MB.send({ cmd: "vaultDeleteDocument", id: item.id });
      });

      actions.appendChild(editBtn);
      actions.appendChild(delBtn);

      row.appendChild(info);
      row.appendChild(actions);
      list.appendChild(row);
    });
  }

  $("vault-wipe-all").addEventListener("click", function () {
    var word = MB.t("modal.confirmWordReset");
    openModal({
      mode: "type",
      title: MB.t("settings.autofill.wipeVault"),
      desc: MB.t("settings.autofill.subtitle"),
      word: word,
      confirmLabel: MB.t("modal.confirmAction"),
      onConfirm: function () {
        MB.send({ cmd: "vaultWipeAll", confirm: "RESET" });
      },
    });
  });

  function renderAllVault() {
    renderVaultPrivateState();
    renderVaultCounts();
    renderVaultPasswords();
    renderVaultPayments();
    renderVaultContacts();
    renderVaultDocuments();
  }

  function upsertById(arr, item) {
    if (!item) return arr;
    var found = false;
    var next = arr.map(function (el) {
      if (el.id === item.id) {
        found = true;
        return item;
      }
      return el;
    });
    if (!found) next.unshift(item);
    return next;
  }

  // ------------------------------------------------------------------
  // 8. Downloads
  // ------------------------------------------------------------------

  var folder = $("download-folder");
  var folderHint = $("folder-hint");

  function isAbsolutePath(p) {
    return /^\//.test(p) || /^[A-Za-z]:[\\/]/.test(p) || /^\\\\[^\\]/.test(p);
  }

  function setFolderError(on) {
    folderError = !!on;
    folder.classList.toggle("invalid", folderError);
    folderHint.classList.toggle("error", folderError);
    folderHint.textContent = MB.t(folderError ? "settings.downloads.folderInvalid" : "settings.downloads.folderHint");
  }

  function commitFolder() {
    if (!config) return;
    var value = folder.value.trim();
    if (value && !isAbsolutePath(value)) {
      setFolderError(true);
      return;
    }
    setFolderError(false);
    if ((config.downloads.folder || "") === value) return;
    config.downloads.folder = value;
    save(0);
  }

  folder.addEventListener("change", commitFolder);
  folder.addEventListener("keydown", function (e) {
    if (e.key === "Enter") commitFolder();
  });
  folder.addEventListener("input", function () { setFolderError(false); });

  $("pick-download-folder").addEventListener("click", function () {
    MB.send({ cmd: "pickDownloadFolder" });
  });

  $("reset-download-folder").addEventListener("click", function () {
    if (!config) return;
    setFolderError(false);
    config.downloads.folder = "";
    folder.value = "";
    save(0);
  });

  $("open-downloads-page").addEventListener("click", function () {
    MB.send({ cmd: "openPage", page: "downloads" });
  });

  $("clear-downloads-history").addEventListener("click", function () {
    openModal({
      mode: "checkbox",
      title: MB.t("settings.downloads.clearHistory"),
      desc: MB.t("settings.downloads.subtitle"),
      ackLabel: MB.t("modal.clearAcknowledge"),
      confirmLabel: MB.t("settings.downloads.clearHistory"),
      onConfirm: function () {
        MB.send({ cmd: "clearDownloads" });
        toast(MB.t("settings.privacy.cleared"));
      },
    });
  });

  function renderPageLinks() {
    var container = $("page-links");
    container.textContent = "";
    ["history", "bookmarks", "downloads"].forEach(function (name) {
      var a = document.createElement("a");
      a.textContent = MB.t("settings.downloads.open" + name.charAt(0).toUpperCase() + name.slice(1));
      a.href = (MB.meta.pages && MB.meta.pages[name]) || "#";
      container.appendChild(a);
    });
  }
  renderPageLinks();

  // ------------------------------------------------------------------
  // 9. Site Scripts & Styles
  // ------------------------------------------------------------------

  var scriptEditor = $("script-editor");
  var scriptList = $("script-list");
  var ruleNameInput = $("rule-name");
  var rulePatternInput = $("rule-pattern");
  var ruleCssInput = $("rule-css");
  var ruleJsInput = $("rule-js");

  function closeRuleEditor() {
    editingRuleIndex = null;
    scriptEditor.hidden = true;
    rulePatternInput.classList.remove("invalid");
  }

  function openRuleEditor(index) {
    editingRuleIndex = index;
    var existing = index >= 0 ? userRules[index] : null;
    ruleNameInput.value = existing ? (existing.name || "") : "";
    rulePatternInput.value = existing ? (existing.pattern || "") : "";
    ruleCssInput.value = existing ? (existing.css || "") : "";
    ruleJsInput.value = existing ? (existing.js || "") : "";
    rulePatternInput.classList.remove("invalid");
    scriptEditor.hidden = false;
    ruleNameInput.focus();
  }

  function saveRulesToBackend() {
    MB.send({ cmd: "saveUserscripts", rules: userRules });
    toast(MB.t("settings.saved"));
  }

  function renderRules() {
    scriptList.textContent = "";
    if (!userRules.length) {
      var emptyCard = document.createElement("div");
      emptyCard.className = "card empty-card";
      emptyCard.textContent = MB.t("settings.scripts.empty");
      scriptList.appendChild(emptyCard);
      return;
    }
    userRules.forEach(function (rule, idx) {
      var card = document.createElement("div");
      card.className = "card rule-item" + (rule.enabled ? "" : " disabled");

      var meta = document.createElement("div");
      meta.className = "rule-meta";
      var nameEl = document.createElement("div");
      nameEl.className = "rule-name";
      nameEl.textContent = rule.name || rule.pattern;
      var patternEl = document.createElement("div");
      patternEl.className = "rule-pattern";
      patternEl.textContent = rule.pattern;
      meta.appendChild(nameEl);
      meta.appendChild(patternEl);

      var actions = document.createElement("div");
      actions.className = "rule-actions";

      var toggle = document.createElement("input");
      toggle.type = "checkbox";
      toggle.className = "switch";
      toggle.checked = !!rule.enabled;
      var stateLabel = MB.t(rule.enabled ? "settings.scripts.enabled" : "settings.scripts.disabled");
      toggle.title = stateLabel;
      toggle.setAttribute("aria-label", stateLabel);
      toggle.addEventListener("change", function () {
        userRules[idx].enabled = toggle.checked;
        renderRules();
        saveRulesToBackend();
      });

      var editBtn = document.createElement("button");
      editBtn.type = "button";
      editBtn.className = "btn ghost";
      editBtn.textContent = MB.t("settings.scripts.edit");
      editBtn.addEventListener("click", function () { openRuleEditor(idx); });

      var delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn ghost danger";
      delBtn.textContent = MB.t("settings.scripts.delete");
      delBtn.addEventListener("click", function () {
        userRules.splice(idx, 1);
        if (editingRuleIndex === idx) closeRuleEditor();
        else if (editingRuleIndex !== null && editingRuleIndex > idx) editingRuleIndex -= 1;
        renderRules();
        saveRulesToBackend();
      });

      actions.appendChild(toggle);
      actions.appendChild(editBtn);
      actions.appendChild(delBtn);

      card.appendChild(meta);
      card.appendChild(actions);
      scriptList.appendChild(card);
    });
  }

  $("add-script").addEventListener("click", function () { openRuleEditor(-1); });
  $("rule-cancel").addEventListener("click", closeRuleEditor);
  rulePatternInput.addEventListener("input", function () {
    rulePatternInput.classList.remove("invalid");
  });

  $("rule-save").addEventListener("click", function () {
    var pattern = rulePatternInput.value.trim();
    if (!pattern) {
      rulePatternInput.classList.add("invalid");
      rulePatternInput.focus();
      return;
    }
    var name = ruleNameInput.value.trim() || pattern;
    var existing = editingRuleIndex !== null && editingRuleIndex >= 0 ? userRules[editingRuleIndex] : null;
    var rule = {
      id: existing && existing.id ? existing.id : ("rule-" + Date.now()),
      name: name,
      pattern: pattern,
      enabled: existing ? !!existing.enabled : true,
      css: ruleCssInput.value,
      js: ruleJsInput.value,
    };
    if (existing) {
      userRules[editingRuleIndex] = rule;
    } else {
      userRules.push(rule);
    }
    closeRuleEditor();
    renderRules();
    saveRulesToBackend();
  });

  renderRules();

  // ------------------------------------------------------------------
  // 10. 3-Step Migration Wizard & Undo Last Import
  // ------------------------------------------------------------------

  var migTabBrowsers = $("mig-tab-browsers");
  var migTabFiles = $("mig-tab-files");
  var migPaneBrowsers = $("mig-pane-browsers");
  var migPaneFiles = $("mig-pane-files");

  var undoBar = $("undo-import-bar");
  var undoText = $("undo-import-text");
  var undoBtn = $("undo-import-btn");

  var scanBrowsersBtn = $("scan-browsers");
  var browsersHint = $("browsers-hint");
  var browserCardsWrap = $("browser-cards-wrap");
  var browserCards = $("browser-cards");
  var wizNext1 = $("wiz-next-1");
  var wizSelectedName = $("wiz-selected-name");
  var wizPreviewHint = $("wiz-preview-hint");
  var wizPreviewGrid = $("wiz-preview-grid");
  var wizBack2 = $("wiz-back-2");
  var wizRestart = $("wiz-restart");
  var wizProgressArea = $("wiz-progress-area");
  var wizProgressLabel = $("wiz-progress-label");
  var wizProgressPct = $("wiz-progress-pct");
  var wizProgressBar = $("wiz-progress-bar");
  var wizResultArea = $("wiz-result-area");
  var wizResultGrid = $("wiz-result-grid");

  var impBookmarks = $("imp-bookmarks");
  var impPreserveFolders = $("imp-preserve-folders");
  var impHistory = $("imp-history");
  var impHistoryRange = $("imp-history-range");
  var impQuickLinks = $("imp-quicklinks");
  var impSearchEngines = $("imp-search-engines");
  var importBrowserBtn = $("import-browser");
  var importStatus = $("import-status");
  var filesStatus = $("files-status");

  function setMigrationMode(mode) {
    var isBrowsers = mode === "browsers";
    migTabBrowsers.classList.toggle("active", isBrowsers);
    migTabBrowsers.setAttribute("aria-selected", isBrowsers ? "true" : "false");
    migTabFiles.classList.toggle("active", !isBrowsers);
    migTabFiles.setAttribute("aria-selected", isBrowsers ? "false" : "true");
    migPaneBrowsers.hidden = !isBrowsers;
    migPaneFiles.hidden = isBrowsers;
  }

  migTabBrowsers.addEventListener("click", function () { setMigrationMode("browsers"); });
  migTabFiles.addEventListener("click", function () { setMigrationMode("files"); });

  function setWizardStep(step) {
    wizardStep = step;
    [1, 2, 3].forEach(function (n) {
      $("wiz-step-" + n).hidden = n !== step;
      var ind = $("wiz-step-ind-" + n);
      ind.classList.toggle("active", n === step);
      ind.classList.toggle("done", n < step);
    });
  }

  function renderUndoBar() {
    if (!latestBatch || !latestBatch.id) {
      undoBar.hidden = true;
      undoArmed = false;
      clearTimeout(undoArmTimer);
      return;
    }
    undoBar.hidden = false;
    undoText.textContent = "";
    var strong = document.createElement("strong");
    strong.textContent = latestBatch.sourceName || "";
    undoText.appendChild(strong);
    var summary = " — " + MB.t("settings.migration.previewSummary", {
      bookmarks: latestBatch.bookmarksCount || 0,
      folders: latestBatch.foldersCount || 0,
      history: latestBatch.historyCount || 0,
    });
    undoText.appendChild(document.createTextNode(summary));
    undoBtn.textContent = MB.t(undoArmed ? "settings.migration.undoConfirm" : "settings.migration.undoLast");
    undoBtn.classList.toggle("confirm", undoArmed);
  }

  undoBtn.addEventListener("click", function () {
    if (!latestBatch || !latestBatch.id) return;
    if (!undoArmed) {
      undoArmed = true;
      renderUndoBar();
      clearTimeout(undoArmTimer);
      undoArmTimer = setTimeout(function () {
        undoArmed = false;
        renderUndoBar();
      }, 4500);
      return;
    }
    undoArmed = false;
    clearTimeout(undoArmTimer);
    MB.send({ cmd: "undoImportBatch", batchId: latestBatch.id });
  });

  function selectedBrowser() {
    for (var i = 0; i < detectedBrowsers.length; i++) {
      if (detectedBrowsers[i].id === selectedBrowserId) return detectedBrowsers[i];
    }
    return null;
  }

  function browserDisplayName(b) {
    return b.profileName && b.profileName !== b.name ? b.name + " (" + b.profileName + ")" : b.name;
  }

  function addStatCell(container, num, label) {
    var box = document.createElement("div");
    box.className = "preview-stat";
    var val = document.createElement("span");
    val.className = "preview-stat-num";
    val.textContent = String(num != null ? num : 0);
    var lbl = document.createElement("span");
    lbl.className = "preview-stat-label";
    lbl.textContent = label;
    box.appendChild(val);
    box.appendChild(lbl);
    container.appendChild(box);
  }

  function updateImportButtonState() {
    var b = selectedBrowser();
    var anyChecked =
      (!impBookmarks.disabled && impBookmarks.checked) ||
      (!impHistory.disabled && impHistory.checked) ||
      (!impQuickLinks.disabled && impQuickLinks.checked) ||
      (!impSearchEngines.disabled && impSearchEngines.checked);
    importBrowserBtn.disabled = !b || !anyChecked || importingBrowser;
    impPreserveFolders.disabled = impBookmarks.disabled || !impBookmarks.checked;
  }

  function syncImportCheckboxes() {
    var b = selectedBrowser();
    wizNext1.disabled = !b;
    if (!b) {
      impBookmarks.disabled = true;
      impHistory.disabled = true;
      impQuickLinks.disabled = true;
      impSearchEngines.disabled = true;
      updateImportButtonState();
      return;
    }
    var hasBm = b.hasBookmarks !== false && (!currentPreview || currentPreview.bookmarksCount > 0 || currentPreview.foldersCount > 0);
    var hasHist = b.hasHistory !== false && (!currentPreview || currentPreview.historyCount > 0);
    var hasQl = currentPreview ? currentPreview.quickLinksCount > 0 : (b.hasTopSites !== false || hasBm || hasHist);
    var hasSe = currentPreview ? currentPreview.searchEnginesCount > 0 : !!b.hasSearchEngines;

    impBookmarks.disabled = !hasBm;
    if (!hasBm) impBookmarks.checked = false;
    impHistory.disabled = !hasHist;
    if (!hasHist) impHistory.checked = false;
    impQuickLinks.disabled = !hasQl;
    if (!hasQl) impQuickLinks.checked = false;
    impSearchEngines.disabled = !hasSe;
    if (!hasSe) impSearchEngines.checked = false;

    if (!impBookmarks.checked && !impHistory.checked && !impQuickLinks.checked && !impSearchEngines.checked) {
      if (hasBm) impBookmarks.checked = true;
      else if (hasHist) impHistory.checked = true;
      else if (hasQl) impQuickLinks.checked = true;
      else if (hasSe) impSearchEngines.checked = true;
    }
    updateImportButtonState();
  }

  function requestPreviewForSelected() {
    var b = selectedBrowser();
    if (!b) return;
    loadingPreview = true;
    currentPreview = null;
    renderPreview();
    MB.send({
      cmd: "previewBrowser",
      browserId: b.id,
      historyRange: impHistoryRange.value || "days90",
    });
  }

  function renderPreview() {
    var b = selectedBrowser();
    wizSelectedName.textContent = b ? browserDisplayName(b) : "";
    wizPreviewGrid.textContent = "";
    if (!b) {
      wizPreviewHint.textContent = "";
      return;
    }
    if (loadingPreview) {
      wizPreviewHint.textContent = MB.t("settings.migration.previewLoading");
      return;
    }
    if (!currentPreview) {
      wizPreviewHint.textContent = "";
      return;
    }
    var summary = MB.t("settings.migration.previewSummary", {
      bookmarks: currentPreview.bookmarksCount || 0,
      folders: currentPreview.foldersCount || 0,
      history: currentPreview.historyCount || 0,
    });
    if (currentPreview.detectedDefaultSearch && currentPreview.detectedDefaultSearch.name) {
      summary += " · " + currentPreview.detectedDefaultSearch.name;
    }
    wizPreviewHint.textContent = summary;
    addStatCell(wizPreviewGrid, currentPreview.bookmarksCount || 0, MB.t("settings.migration.importBookmarks"));
    addStatCell(wizPreviewGrid, currentPreview.foldersCount || 0, MB.t("settings.migration.foldersAdded"));
    addStatCell(wizPreviewGrid, currentPreview.historyCount || 0, MB.t("settings.migration.importHistory"));
    addStatCell(wizPreviewGrid, currentPreview.quickLinksCount || 0, MB.t("settings.migration.importQuickLinks"));
    addStatCell(wizPreviewGrid, currentPreview.searchEnginesCount || 0, MB.t("settings.migration.searchEnginesFound"));
  }

  function renderBrowsers() {
    browserCards.textContent = "";
    if (scanningBrowsers) {
      browserCardsWrap.hidden = true;
      browsersHint.textContent = MB.t("settings.migration.detecting");
      scanBrowsersBtn.disabled = true;
      wizNext1.disabled = true;
      return;
    }
    scanBrowsersBtn.disabled = false;
    if (!detectedBrowsers.length) {
      browserCardsWrap.hidden = true;
      browsersHint.textContent = browsersScanned ? MB.t("settings.migration.noBrowsers") : "";
      selectedBrowserId = "";
      wizNext1.disabled = true;
      syncImportCheckboxes();
      return;
    }
    if (!selectedBrowser()) {
      selectedBrowserId = detectedBrowsers[0].id;
    }
    browsersHint.textContent = "";
    browserCardsWrap.hidden = false;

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
        requestPreviewForSelected();
      });
      browserCards.appendChild(card);
    });
    syncImportCheckboxes();
  }

  function scanInstalledBrowsers() {
    browsersScanned = true;
    scanningBrowsers = true;
    renderBrowsers();
    MB.send({ cmd: "detectBrowsers" });
  }

  scanBrowsersBtn.addEventListener("click", scanInstalledBrowsers);

  wizNext1.addEventListener("click", function () {
    if (!selectedBrowser()) return;
    setWizardStep(2);
    if (!currentPreview || currentPreview.browserId !== selectedBrowserId) {
      requestPreviewForSelected();
    } else {
      renderPreview();
    }
  });

  wizBack2.addEventListener("click", function () { setWizardStep(1); });
  wizRestart.addEventListener("click", function () { setWizardStep(1); });

  impHistoryRange.addEventListener("change", function () {
    if (selectedBrowser()) requestPreviewForSelected();
  });

  $("import-kinds").addEventListener("change", updateImportButtonState);

  function selectedDuplicatePolicy() {
    var checked = document.querySelector('input[name="imp-dup"]:checked');
    return checked ? checked.value : "skip";
  }

  function setProgress(stage, percent) {
    var pct = Math.max(0, Math.min(100, Number(percent) || 0));
    var key = "settings.migration.progressReading";
    if (stage === "history") key = "settings.migration.progressHistory";
    else if (stage === "search" || stage === "searchEngines") key = "settings.migration.progressSearch";
    else if (stage === "saving" || stage === "done") key = "settings.migration.progressSaving";
    wizProgressLabel.textContent = MB.t(key);
    wizProgressPct.textContent = pct + "%";
    wizProgressBar.style.transform = "scaleX(" + (pct / 100) + ")";
  }

  importBrowserBtn.addEventListener("click", function () {
    var b = selectedBrowser();
    if (!b || importingBrowser) return;
    pendingFileImport = null;
    importingBrowser = true;
    updateImportButtonState();
    setWizardStep(3);
    wizProgressArea.hidden = false;
    wizResultArea.hidden = true;
    setProgress("reading", 5);
    MB.send({
      cmd: "importFrom" + "BrowserV3",
      browserId: b.id,
      bookmarks: !impBookmarks.disabled && impBookmarks.checked,
      preserveFolders: !impPreserveFolders.disabled && impPreserveFolders.checked,
      history: !impHistory.disabled && impHistory.checked,
      historyRange: impHistoryRange.value || "days90",
      quickLinks: !impQuickLinks.disabled && impQuickLinks.checked,
      searchEngines: !impSearchEngines.disabled && impSearchEngines.checked,
      duplicatePolicy: selectedDuplicatePolicy(),
    });
  });

  function showFilesStatus(text, tone) {
    filesStatus.hidden = !text;
    filesStatus.className = "status-line" + (tone ? " " + tone : "");
    filesStatus.textContent = text || "";
  }

  function handleUploadedBackupFile(file) {
    if (!file) return;
    var name = (file.name || "").toLowerCase();
    var reader = new FileReader();
    reader.onload = function () {
      if (typeof reader.result !== "string") return;
      if (name.endsWith(".json")) {
        pendingFileImport = "json";
        MB.send({ cmd: "importPortableConfig", json: reader.result });
      } else if (name.endsWith(".html") || name.endsWith(".htm")) {
        pendingFileImport = "html";
        MB.send({ cmd: "importBookmarksHtml", html: reader.result });
      } else {
        showFilesStatus(MB.t("settings.migration.importFailed", { error: ".html / .json" }), "error");
      }
    };
    reader.readAsText(file);
  }

  var dropzone = $("mig-dropzone");
  var dropFileInput = $("mig-drop-file");
  dropzone.addEventListener("click", function () { dropFileInput.click(); });
  dropzone.addEventListener("keydown", function (e) {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      dropFileInput.click();
    }
  });
  dropFileInput.addEventListener("change", function () {
    var file = dropFileInput.files && dropFileInput.files[0];
    dropFileInput.value = "";
    handleUploadedBackupFile(file);
  });
  ["dragenter", "dragover"].forEach(function (ev) {
    dropzone.addEventListener(ev, function (e) {
      e.preventDefault();
      dropzone.classList.add("dragover");
    });
  });
  ["dragleave", "drop"].forEach(function (ev) {
    dropzone.addEventListener(ev, function (e) {
      e.preventDefault();
      dropzone.classList.remove("dragover");
    });
  });
  dropzone.addEventListener("drop", function (e) {
    var file = e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files[0];
    handleUploadedBackupFile(file);
  });

  function wireFileImport(buttonId, inputId, onRead) {
    var btn = $(buttonId);
    var input = $(inputId);
    btn.addEventListener("click", function () { input.click(); });
    input.addEventListener("change", function () {
      var file = input.files && input.files[0];
      input.value = "";
      if (!file) return;
      var reader = new FileReader();
      reader.onload = function () {
        if (typeof reader.result === "string") onRead(reader.result);
      };
      reader.readAsText(file);
    });
  }

  $("export-html").addEventListener("click", function () {
    MB.send({ cmd: "exportBookmarksHtml" });
  });
  wireFileImport("import-html", "import-html-file", function (text) {
    pendingFileImport = "html";
    MB.send({ cmd: "importBookmarksHtml", html: text });
  });

  $("export-json").addEventListener("click", function () {
    MB.send({ cmd: "exportPortableConfig" });
  });
  wireFileImport("import-json", "import-json-file", function (text) {
    pendingFileImport = "json";
    MB.send({ cmd: "importPortableConfig", json: text });
  });

  // ------------------------------------------------------------------
  // 11. About & Updates
  // ------------------------------------------------------------------

  var updateChannelSelect = $("update-channel");
  var updateStatusEl = $("update-status");
  var updateDetailsEl = $("update-details");
  var updateNotesEl = $("update-notes");
  var checkUpdatesBtn = $("check-updates");

  function renderUpdateChannel() {
    if (!config || !config.updates) return;
    updateChannelSelect.value = config.updates.channel || "stable";
  }

  updateChannelSelect.addEventListener("change", function () {
    if (!config) return;
    var ch = updateChannelSelect.value === "beta" ? "beta" : "stable";
    config.updates.channel = ch;
    updateState = { status: "checking", info: null, currentVersion: "", errorKey: "" };
    renderUpdateStatus();
    MB.send({ cmd: "checkUpdatesChannel", channel: ch });
  });

  function renderUpdateStatus() {
    var ver = updateState.currentVersion || MB.meta.displayVersion || MB.meta.version || "";
    updateStatusEl.className = "label";
    checkUpdatesBtn.disabled = updateState.status === "checking";

    if (updateState.status === "checking") {
      updateStatusEl.textContent = MB.t("settings.about.checkingUpdates");
      updateDetailsEl.hidden = true;
    } else if (updateState.status === "available" && updateState.info) {
      updateStatusEl.textContent = MB.t("settings.about.updateReady", { version: updateState.info.version || "" });
      var notes = (updateState.info.notes || "").trim();
      updateNotesEl.textContent = notes;
      updateNotesEl.hidden = !notes;
      updateDetailsEl.hidden = false;
    } else if (updateState.status === "upToDate") {
      updateStatusEl.textContent = MB.t("settings.about.updateUpToDateVersion", { version: ver });
      updateDetailsEl.hidden = true;
    } else if (updateState.status === "error") {
      updateStatusEl.className = "label error";
      updateStatusEl.textContent = MB.t(updateState.errorKey || "settings.about.updateError");
      updateDetailsEl.hidden = true;
    } else {
      updateStatusEl.textContent = MB.t("about.version", { version: ver });
      updateDetailsEl.hidden = true;
    }
  }

  checkUpdatesBtn.addEventListener("click", function () {
    updateState = { status: "checking", info: null, currentVersion: "", errorKey: "" };
    renderUpdateStatus();
    MB.send({ cmd: "checkForUpdates" });
  });

  $("update-download").addEventListener("click", function () {
    MB.send({ cmd: "openUpdateRelease" });
  });

  $("update-skip").addEventListener("click", function () {
    if (!updateState.info || !updateState.info.version) return;
    MB.send({ cmd: "skipUpdateVersion", version: updateState.info.version });
    updateState = { status: "idle", info: null, currentVersion: "", errorKey: "" };
    renderUpdateStatus();
    toast(MB.t("settings.saved"));
  });

  $("reset").addEventListener("click", function () {
    var word = MB.t("modal.confirmWordReset");
    openModal({
      mode: "type",
      title: MB.t("modal.dangerTitleReset"),
      desc: MB.t("modal.dangerDescReset"),
      word: word,
      confirmLabel: MB.t("modal.confirmAction"),
      onConfirm: function () {
        MB.send({ cmd: "resetConfig" });
        toast(MB.t("settings.saved"));
      },
    });
  });

  // ------------------------------------------------------------------
  // In-App Uninstaller Modal
  // ------------------------------------------------------------------

  var uninstallModal = $("uninstall-modal");
  var uninstallDialog = $("uninstall-dialog");
  var uninstallOptionCard = $("uninstall-option-card");
  var uninstallDeleteCb = $("uninstall-delete-data");
  var uninstallDangerBox = $("uninstall-danger-box");
  var uninstallConfirmWipeCb = $("uninstall-confirm-wipe");
  var uninstallStatusEl = $("uninstall-status");
  var uninstallCancelBtn = $("btn-uninstall-cancel");
  var uninstallConfirmBtn = $("btn-uninstall-confirm");
  var uninstallBusy = false;
  var uninstallLastFocused = null;

  function setUninstallStatus(text, isError) {
    uninstallStatusEl.textContent = text || "";
    uninstallStatusEl.className = isError ? "uninstall-status error" : "uninstall-status";
    uninstallStatusEl.hidden = !text;
  }

  function updateUninstallUi() {
    var wipe = Boolean(uninstallDeleteCb.checked);
    var wasHidden = uninstallDangerBox.hidden;
    uninstallOptionCard.classList.toggle("is-danger", wipe);
    uninstallDangerBox.hidden = !wipe;
    if (!wipe) {
      uninstallConfirmWipeCb.checked = false;
    } else if (wasHidden) {
      triggerEnterAnim(uninstallDangerBox, "mb-section-enter", 250);
    }
    uninstallConfirmBtn.className = wipe ? "btn danger confirm" : "btn primary";
    uninstallConfirmBtn.disabled = uninstallBusy || (wipe && !uninstallConfirmWipeCb.checked);
    uninstallCancelBtn.disabled = uninstallBusy;
    uninstallDeleteCb.disabled = uninstallBusy;
    uninstallConfirmWipeCb.disabled = uninstallBusy;
  }

  function openUninstallModal() {
    uninstallLastFocused = document.activeElement;
    uninstallBusy = false;
    uninstallDeleteCb.checked = false;
    uninstallConfirmWipeCb.checked = false;
    setUninstallStatus("", false);
    updateUninstallUi();
    uninstallModal.hidden = false;
    triggerEnterAnim(uninstallModal, "mb-fade-enter", 250);
    triggerEnterAnim(uninstallDialog, "mb-modal-enter", 250);
    setTimeout(function () {
      uninstallCancelBtn.focus();
    }, 0);
  }

  function closeUninstallModal() {
    if (uninstallBusy) return;
    uninstallModal.hidden = true;
    uninstallDeleteCb.checked = false;
    uninstallConfirmWipeCb.checked = false;
    setUninstallStatus("", false);
    updateUninstallUi();
    if (
      uninstallLastFocused &&
      typeof uninstallLastFocused.focus === "function" &&
      document.contains(uninstallLastFocused)
    ) {
      uninstallLastFocused.focus();
    }
    uninstallLastFocused = null;
  }

  $("btn-open-uninstall").addEventListener("click", openUninstallModal);
  $("btn-open-uninstall-data").addEventListener("click", openUninstallModal);

  uninstallDeleteCb.addEventListener("change", function () {
    setUninstallStatus("", false);
    updateUninstallUi();
  });

  uninstallConfirmWipeCb.addEventListener("change", function () {
    setUninstallStatus("", false);
    updateUninstallUi();
  });

  uninstallCancelBtn.addEventListener("click", closeUninstallModal);
  uninstallModal.addEventListener("click", function (e) {
    if (e.target === uninstallModal) closeUninstallModal();
  });

  uninstallConfirmBtn.addEventListener("click", function () {
    if (uninstallBusy || uninstallConfirmBtn.disabled) return;
    uninstallBusy = true;
    updateUninstallUi();
    setUninstallStatus(MB.t("uninstall.starting"), false);
    MB.send({ cmd: "uninstallApp", deleteData: Boolean(uninstallDeleteCb.checked) });
  });

  document.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && !uninstallModal.hidden) {
      e.preventDefault();
      e.stopPropagation();
      closeUninstallModal();
    }
  });

  var aboutVersionEl = $("about-version");
  aboutVersionEl.textContent = MB.meta.displayVersion || MB.meta.version || "";
  if (MB.meta.version) {
    aboutVersionEl.title = MB.meta.version;
  }
  $("about-repo").textContent = (MB.meta.repository || "").replace(/^https?:\/\//, "");
  $("about-repo").href = MB.meta.repository || "#";
  $("about-page").href = (MB.meta.pages && MB.meta.pages.about) || "#";
  $("about-page-label").textContent = MB.t("about.title");
  renderUpdateStatus();

  // ------------------------------------------------------------------
  // Live Locale Refresh
  // ------------------------------------------------------------------

  function renderStats() {
    if (!lastStats) return;
    $("tab-status").textContent = MB.t("settings.performance.status", {
      awake: lastStats.awake,
      sleeping: lastStats.sleeping,
    });
    $("blocked-count").textContent = MB.t("settings.privacy.blockedCount", {
      count: lastStats.blocked,
    });
  }

  window.mbOnLocaleChange = function () {
    document.title = MB.t("settings.title");
    $("about-page-label").textContent = MB.t("about.title");
    renderLanguages();
    renderClipboardOptions();
    renderPageLinks();
    renderCustomTheme();
    renderStartup();
    renderEnergySaver();
    renderPreload();
    renderPausedSites();
    renderAdblockTier();
    renderAdblockUpdateStatus();
    if (vaultLoaded) renderAllVault();
    renderBrowsers();
    renderPreview();
    renderUndoBar();
    renderRules();
    renderUpdateStatus();
    renderStats();
    updateNewTabPreview();
    setCustomError(customUrlError);
    setFolderError(folderError);
    setClearError(clearError);
  };

  // ------------------------------------------------------------------
  // Messages from Rust
  // ------------------------------------------------------------------

  function handleImportResult(msg) {
    var kind = msg.kind || pendingFileImport;
    pendingFileImport = null;
    importingBrowser = false;
    updateImportButtonState();

    if (msg.latestImportBatch) {
      latestBatch = msg.latestImportBatch;
      renderUndoBar();
    }

    var err = msg.error || (Array.isArray(msg.errors) && msg.errors.length ? msg.errors.join("; ") : "");
    if (msg.ok === false || (err && msg.ok !== true)) {
      var failText = MB.t("settings.migration.importFailed", { error: err });
      if (kind === "html" || kind === "json" || kind === "portable") {
        showFilesStatus(failText, "error");
      } else {
        setWizardStep(3);
        wizProgressArea.hidden = true;
        wizResultArea.hidden = false;
        wizResultGrid.textContent = "";
        importStatus.className = "hint error";
        importStatus.textContent = failText;
      }
      toast(failText);
      return;
    }

    if (kind === "html") {
      var count = msg.bookmarksImported != null ? msg.bookmarksImported : (msg.count || 0);
      var htmlMsg = MB.t("settings.migration.htmlImported", { count: count });
      showFilesStatus(htmlMsg, "ok");
      toast(htmlMsg);
      return;
    }

    if (kind === "json" || kind === "portable") {
      var jsonMsg = MB.t("settings.migration.jsonImported");
      showFilesStatus(jsonMsg, "ok");
      toast(jsonMsg);
      MB.send({ cmd: "getState" });
      MB.send({ cmd: "getUserscripts" });
      return;
    }

    var bmCount = msg.bookmarksImported != null ? msg.bookmarksImported : (msg.bookmarksAdded || 0);
    var histCount = msg.historyImported != null ? msg.historyImported : (msg.historyAdded || 0);
    var linksCount = msg.quickLinksAdded || 0;
    var foldersCount = msg.foldersAdded || 0;
    var seCount = msg.searchEnginesFound || 0;
    var skippedCount = msg.bookmarksSkipped != null ? msg.bookmarksSkipped : (msg.duplicatesSkipped || 0);

    var doneMsg = MB.t("settings.migration.importDone", {
      bookmarks: bmCount,
      history: histCount,
      links: linksCount,
    });
    setWizardStep(3);
    wizProgressArea.hidden = true;
    wizResultArea.hidden = false;
    importStatus.className = "hint ok";
    importStatus.textContent = doneMsg;
    wizResultGrid.textContent = "";
    addStatCell(wizResultGrid, bmCount, MB.t("settings.migration.importBookmarks"));
    addStatCell(wizResultGrid, foldersCount, MB.t("settings.migration.foldersAdded"));
    addStatCell(wizResultGrid, histCount, MB.t("settings.migration.importHistory"));
    addStatCell(wizResultGrid, linksCount, MB.t("settings.migration.importQuickLinks"));
    addStatCell(wizResultGrid, seCount, MB.t("settings.migration.searchEnginesFound"));
    addStatCell(wizResultGrid, skippedCount, MB.t("settings.migration.duplicatesSkipped"));
    toast(doneMsg);
  }

  window.mbReceive = function (msg) {
    if (!msg) return;

    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }

    if (msg.type === "uninstallResult") {
      if (!msg.ok) {
        uninstallBusy = false;
        updateUninstallUi();
        setUninstallStatus(MB.t("uninstall.error", { error: msg.error || "" }), true);
      }
      return;
    }

    if (msg.type === "cleared") {
      toast(MB.t(msg.ok ? "settings.privacy.cleared" : "settings.privacy.clearFailed"));
      return;
    }

    if (msg.type === "bookmarksDeleted" || msg.type === "factoryResetDone") {
      toast(MB.t(msg.ok ? "settings.privacy.cleared" : "settings.privacy.clearFailed"));
      return;
    }

    if (msg.type === "autostartResult") {
      autostartEnabled = !!msg.enabled;
      if (typeof msg.autostartBlocked === "boolean") {
        autostartBlocked = msg.autostartBlocked;
      } else if (typeof msg.blocked === "boolean") {
        autostartBlocked = msg.blocked;
      } else if (msg.ok) {
        autostartBlocked = false;
      }
      if (autostartBlocked) autostartEnabled = false;
      autostartMessage = (!msg.ok && msg.error) ? String(msg.error) : "";
      renderStartup();
      if (msg.ok) {
        toast(MB.t("settings.saved"));
      } else if (msg.error) {
        toast(String(msg.error));
      }
      return;
    }

    if (msg.type === "powerStatus") {
      clearSectionEnterAnims();
      if (msg.status) powerStatus = msg.status;
      energySaverActive = !!msg.active;
      if (Array.isArray(msg.availableModes)) availableEnergyModes = msg.availableModes;
      renderEnergySaver();
      return;
    }

    if (msg.type === "vaultData") {
      if (typeof msg.isPrivate === "boolean") isPrivate = msg.isPrivate;
      if (msg.ok) {
        vaultPasswords = Array.isArray(msg.passwords) ? msg.passwords : [];
        vaultPayments = Array.isArray(msg.payments) ? msg.payments : [];
        vaultContacts = Array.isArray(msg.contacts) ? msg.contacts : [];
        vaultDocuments = Array.isArray(msg.documents) ? msg.documents : [];
        if (msg.counts) vaultCounts = msg.counts;
      }
      renderAllVault();
      return;
    }

    if (msg.type === "vaultSaved") {
      if (!msg.ok) {
        toast(msg.error || MB.t("settings.privacy.clearFailed"));
        return;
      }
      if (msg.counts) vaultCounts = msg.counts;
      if (msg.kind === "password") {
        vaultPasswords = upsertById(vaultPasswords, msg.entry);
        closePasswordForm();
      } else if (msg.kind === "payment") {
        vaultPayments = upsertById(vaultPayments, msg.entry);
        closePaymentForm();
      } else if (msg.kind === "contact") {
        vaultContacts = upsertById(vaultContacts, msg.entry);
        closeContactForm();
      } else if (msg.kind === "document") {
        vaultDocuments = upsertById(vaultDocuments, msg.entry);
        closeDocumentForm();
      }
      renderAllVault();
      toast(MB.t("settings.saved"));
      return;
    }

    if (msg.type === "vaultDeleted") {
      if (!msg.ok) return;
      if (msg.counts) vaultCounts = msg.counts;
      if (msg.kind === "password") {
        vaultPasswords = vaultPasswords.filter(function (x) { return x.id !== msg.id; });
      } else if (msg.kind === "payment") {
        vaultPayments = vaultPayments.filter(function (x) { return x.id !== msg.id; });
      } else if (msg.kind === "contact") {
        vaultContacts = vaultContacts.filter(function (x) { return x.id !== msg.id; });
      } else if (msg.kind === "document") {
        vaultDocuments = vaultDocuments.filter(function (x) { return x.id !== msg.id; });
      }
      renderAllVault();
      toast(MB.t("settings.saved"));
      return;
    }

    if (msg.type === "vaultCleared") {
      if (msg.ok) {
        vaultPasswords = [];
        if (msg.counts) vaultCounts = msg.counts;
        renderAllVault();
        toast(MB.t("settings.privacy.cleared"));
      }
      return;
    }

    if (msg.type === "vaultWiped") {
      if (msg.ok) {
        vaultPasswords = [];
        vaultPayments = [];
        vaultContacts = [];
        vaultDocuments = [];
        vaultCounts = msg.counts || { passwords: 0, payments: 0, contacts: 0, documents: 0 };
        renderAllVault();
        toast(MB.t("settings.privacy.cleared"));
      }
      return;
    }

    if (msg.type === "vaultImportResult") {
      if (msg.ok) {
        toast(MB.t("settings.autofill.csvImported", {
          added: msg.imported || 0,
          skipped: msg.skipped || 0,
        }));
        MB.send({ cmd: "vaultList" });
      } else {
        toast(MB.t("settings.migration.importFailed", { error: msg.error || "" }));
      }
      return;
    }

    if (msg.type === "vaultExportResult") {
      if (msg.ok) {
        toast(MB.t("settings.autofill.csvExported", { path: msg.path || msg.fileName || "" }));
      } else {
        toast(MB.t("settings.migration.importFailed", { error: msg.error || "" }));
      }
      return;
    }

    if (msg.type === "secretCopied") {
      toast(MB.t("settings.autofill.copied"));
      return;
    }

    if (msg.type === "adblockUpdateStatus") {
      if (Array.isArray(msg.adblockSources)) adblockSources = msg.adblockSources;
      else if (Array.isArray(msg.sources)) adblockSources = msg.sources;
      if (typeof msg.adblockRuleCount === "number") adblockRuleCount = msg.adblockRuleCount;
      else if (typeof msg.ruleCount === "number") adblockRuleCount = msg.ruleCount;
      if (msg.status === "updated") {
        adblockUpdateState = "updated";
        toast(MB.t("settings.adblock.updated"));
      } else if (msg.status === "upToDate") {
        adblockUpdateState = "upToDate";
        toast(MB.t("settings.adblock.upToDate"));
      } else {
        adblockUpdateState = "error";
        toast(MB.t("settings.adblock.updateError"));
      }
      renderAdblockTier();
      renderAdblockUpdateStatus();
      return;
    }

    if (msg.type === "wallpaperResult") {
      if (msg.ok) {
        wallpaperUrl = msg.wallpaperUrl || null;
        if (config && config.newTab) {
          config.newTab.hasWallpaper = !!wallpaperUrl;
          if (wallpaperUrl) config.newTab.backgroundMode = "image";
        }
        renderBindings();
        renderNewTabPrefs();
        toast(MB.t("settings.saved"));
      }
      return;
    }

    if (msg.type === "browsers") {
      scanningBrowsers = false;
      detectedBrowsers = Array.isArray(msg.browsers) ? msg.browsers : [];
      renderBrowsers();
      return;
    }

    if (msg.type === "browserPreview") {
      loadingPreview = false;
      currentPreview = msg.preview || null;
      renderPreview();
      syncImportCheckboxes();
      return;
    }

    if (msg.type === "importProgress") {
      setWizardStep(3);
      wizProgressArea.hidden = false;
      wizResultArea.hidden = true;
      setProgress(msg.stage, msg.percent);
      return;
    }

    if (msg.type === "importResult" || msg.type === "portableImported") {
      if (msg.type === "portableImported") {
        handleImportResult(Object.assign({ kind: "json" }, msg));
      } else {
        handleImportResult(msg);
      }
      return;
    }

    if (msg.type === "latestImportBatch") {
      latestBatch = msg.batch || null;
      renderUndoBar();
      return;
    }

    if (msg.type === "importUndone") {
      latestBatch = null;
      renderUndoBar();
      toast(MB.t("settings.migration.undoDone"));
      return;
    }

    if (msg.type === "exportResult") {
      if (msg.ok) {
        var savedMsg = MB.t("settings.migration.fileSaved", { path: msg.path || "" });
        showFilesStatus(savedMsg, "ok");
        toast(savedMsg);
      } else {
        var expErr = MB.t("settings.migration.importFailed", { error: msg.error || "" });
        showFilesStatus(expErr, "error");
        toast(expErr);
      }
      return;
    }

    if (msg.type === "userscripts") {
      userRules = Array.isArray(msg.rules) ? msg.rules : [];
      renderRules();
      return;
    }

    if (msg.type === "updateStatus") {
      var st = msg.status || "";
      var curVer = msg.currentVersion || MB.meta.version || "";
      if (st === "checking") {
        updateState = { status: "checking", info: null, currentVersion: curVer, errorKey: "" };
      } else if (st === "available" || st === "updateAvailable") {
        updateState = { status: "available", info: msg.info || null, currentVersion: curVer, errorKey: "" };
      } else if (st === "upToDate" || st === "up-to-date" || st === "notModified") {
        updateState = { status: "upToDate", info: null, currentVersion: curVer, errorKey: "" };
      } else if (st === "error") {
        updateState = { status: "error", info: null, currentVersion: curVer, errorKey: msg.errorKey || "settings.about.updateError" };
      } else if (msg.info && msg.info.version) {
        updateState = { status: "available", info: msg.info, currentVersion: curVer, errorKey: "" };
      } else {
        updateState = { status: "idle", info: null, currentVersion: curVer, errorKey: "" };
      }
      renderUpdateStatus();
      return;
    }

    if (msg.type !== "state") return;

    config = msg.config;
    ensureConfigShape(config);

    if (typeof msg.isPrivate === "boolean") isPrivate = msg.isPrivate;
    if (msg.powerStatus) powerStatus = msg.powerStatus;
    if (typeof msg.energySaverActive === "boolean") energySaverActive = msg.energySaverActive;
    if (Array.isArray(msg.availableEnergyModes)) availableEnergyModes = msg.availableEnergyModes;
    if (typeof msg.autostartEnabled === "boolean") autostartEnabled = msg.autostartEnabled;
    if (typeof msg.autostartBlocked === "boolean") autostartBlocked = msg.autostartBlocked;
    if (autostartBlocked) autostartEnabled = false;
    if ("wallpaperUrl" in msg) wallpaperUrl = msg.wallpaperUrl || null;
    if ("latestImportBatch" in msg) {
      latestBatch = msg.latestImportBatch || null;
      renderUndoBar();
    }

    if (Array.isArray(msg.adblockSources)) adblockSources = msg.adblockSources;
    if (typeof msg.adblockRuleCount === "number") {
      adblockRuleCount = msg.adblockRuleCount;
    } else if (msg.stats && typeof msg.stats.adblockRuleCount === "number") {
      adblockRuleCount = msg.stats.adblockRuleCount;
    } else if (msg.stats && typeof msg.stats.ruleCount === "number") {
      adblockRuleCount = msg.stats.ruleCount;
    }

    clearSectionEnterAnims();
    MB.applyAppearance(msg.appearance || config.appearance);
    renderTheme();
    renderCustomTheme();
    renderAccent();
    renderZoom();
    renderWebFontMinSize();
    renderLanguages();
    renderBindings();
    renderNewTabPrefs();
    renderStartup();
    renderEnergySaver();
    renderPreload();
    renderAdblockTier();
    renderAdblockCustomRules();
    renderSearch();
    renderPausedSites();
    renderUpdateChannel();
    if (vaultLoaded) renderVaultPrivateState();

    if (document.activeElement !== folder) {
      folder.value = (config.downloads && config.downloads.folder) || "";
    }
    folder.placeholder = msg.defaultDownloadFolder || "";
    $("restart-hint").hidden = !msg.restartRequired;

    if (msg.stats) {
      lastStats = msg.stats;
      renderStats();
    }

    if ("update" in msg) {
      if (msg.update && msg.update.version) {
        updateState = { status: "available", info: msg.update, currentVersion: MB.meta.version || "", errorKey: "" };
        renderUpdateStatus();
      } else if (updateState.status === "available") {
        updateState = { status: "idle", info: null, currentVersion: MB.meta.version || "", errorKey: "" };
        renderUpdateStatus();
      }
    }
  };

  window.mbPage = window.mbReceive;

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) {
      MB.send({ cmd: "getState" });
      if (activeSectionId === "newtab") updateNewTabPreview();
    } else {
      syncNewTabPreviewClock();
    }
  });

  showSection();
  MB.send({ cmd: "getState" });
})();
