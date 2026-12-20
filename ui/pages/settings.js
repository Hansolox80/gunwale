// Settings page. Controls are bound to config paths with data attributes:
//   <input class="switch" data-bind="performance.memorySaver">
//   <input type="radio" name="appearance.layout" value="compact">
//   <select data-bind="performance.sleepAfter">
// Every change is saved immediately; Rust validates and echoes the result.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };
  var config = null;
  var lastStats = null;
  var saveTimer = null;
  var toastTimer = null;
  var customUrlError = false;
  var folderError = false;
  var clearError = false;

  var browsersScanned = false;
  var scanningBrowsers = false;
  var detectedBrowsers = [];
  var importingBrowser = false;
  var pendingFileImport = null;

  var userRules = [];
  var editingRuleIndex = null; // -1 = new rule, >= 0 = index, null = closed

  var updateState = { status: "idle", info: null };

  var ACCENTS = [
    "#5e8bff", // blue (default)
    "#8b7bff", // violet
    "#c678dd", // orchid
    "#ff6b8b", // rose
    "#f5a524", // amber
    "#4cc38a", // green
    "#2ec4b6", // teal
    "#9aa4b2", // graphite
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

  var CLEAR_LABEL_KEYS = {
    history: "settings.privacy.clearHistory",
    cache: "settings.privacy.clearCache",
    cookies: "settings.privacy.clearCookies",
    downloads: "settings.privacy.clearDownloads",
    favicons: "settings.privacy.clearFavicons",
    sitePrefs: "settings.privacy.clearSitePrefs",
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

  function toast(text) {
    var el = $("toast");
    el.textContent = text;
    el.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { el.classList.remove("show"); }, 1600);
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
    PRIVACY_KEYS.forEach(function (k) {
      config.privacy[k] = preset[k];
    });
    config.privacy.profile = profileName;
  }

  // ------------------------------------------------------------------
  // Double-Confirmation Modal (no alert/confirm/prompt)
  // ------------------------------------------------------------------

  var modalBackdrop = $("modal-backdrop");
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
    } else {
      modalCheckRow.hidden = true;
      modalTypeRow.hidden = false;
      modalTypeLabel.textContent = MB.t("modal.typeToConfirm", { word: opts.word || "" });
      modalTypeInput.value = "";
      modalTypeInput.placeholder = opts.word || "";
    }

    updateModalConfirmState();
    modalBackdrop.hidden = false;

    setTimeout(function () {
      if (opts.mode === "type") modalTypeInput.focus();
      else if (opts.mode === "checkbox") modalAck.focus();
      else modalCancel.focus();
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
  // Navigation between sections
  // ------------------------------------------------------------------

  function showSection() {
    var id = (location.hash || "#appearance").slice(1);
    if (!$(id) || !$(id).classList.contains("section")) id = "appearance";
    document.querySelectorAll(".section").forEach(function (s) { s.hidden = s.id !== id; });
    document.querySelectorAll(".sidebar a").forEach(function (a) {
      a.classList.toggle("active", a.dataset.section === id);
    });
    if (id === "migration" && !browsersScanned) {
      scanInstalledBrowsers();
    }
    if (id === "scripts") {
      MB.send({ cmd: "getUserscripts" });
    }
  }

  window.addEventListener("hashchange", showSection);

  // ------------------------------------------------------------------
  // Theme picker
  // ------------------------------------------------------------------

  var themeGrid = $("theme-grid");
  themeGrid.querySelectorAll(".theme-card").forEach(function (card) {
    card.addEventListener("click", function () {
      if (!config) return;
      if (!config.appearance) config.appearance = {};
      config.appearance.theme = card.dataset.themeId;
      MB.applyAppearance(config.appearance);
      renderTheme();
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
  }

  // ------------------------------------------------------------------
  // Accent colour
  // ------------------------------------------------------------------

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
      MB.applyAppearance(config.appearance);
      renderAccent();
      save();
    });
    swatchBox.insertBefore(b, customWrap);
  });

  $("custom-color").addEventListener("input", function (e) {
    if (!config) return;
    config.appearance.accentColor = e.target.value.toLowerCase();
    MB.applyAppearance(config.appearance);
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

  // ------------------------------------------------------------------
  // Language selectors (#language-select in Appearance + #language in About)
  // ------------------------------------------------------------------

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
      var value = el.type === "checkbox" ? el.checked : el.value;
      setPath(config, path, value);
      if (path.indexOf("privacy.") === 0 && PRIVACY_KEYS.indexOf(path.slice(8)) !== -1) {
        config.privacy.profile = detectPrivacyProfile(config.privacy);
        renderPrivacyProfile();
      }
      renderDependencies();
      save();
    });
  });

  document.querySelectorAll('.segmented input[type="radio"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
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
      setPath(config, el.name, el.value);
      MB.applyAppearance(config.appearance);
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
      if (el.name === "privacy.profile") return;
      el.checked = getPath(config, el.name) === el.value;
    });
    renderPrivacyProfile();
    renderDependencies();
  }

  // Dim settings that only matter when another one is on.
  function renderDependencies() {
    if (!config) return;
    document.querySelectorAll("[data-requires]").forEach(function (row) {
      var on = !!getPath(config, row.dataset.requires);
      row.classList.toggle("disabled", !on);
      row.querySelectorAll("input, select").forEach(function (c) { c.disabled = !on; });
    });
  }

  // ------------------------------------------------------------------
  // Search engine (custom template needs validation before saving)
  // ------------------------------------------------------------------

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

  // ------------------------------------------------------------------
  // Privacy actions: Sleep Now, Clear Browsing Data, Danger Zone
  // ------------------------------------------------------------------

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

  // Sites where the blocker is paused.
  function renderPausedSites() {
    var listEl = $("paused-sites");
    listEl.textContent = "";
    var sites = (config && config.privacy && config.privacy.pausedSites) || [];
    if (!sites.length) {
      var none = document.createElement("li");
      none.className = "chips-empty";
      none.textContent = MB.t("settings.privacy.pausedNone");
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
  // Import & Export (Migration)
  // ------------------------------------------------------------------

  var browserSelect = $("browser-select");
  var browsersHint = $("browsers-hint");
  var scanBrowsersBtn = $("scan-browsers");
  var impBookmarks = $("imp-bookmarks");
  var impHistory = $("imp-history");
  var impQuickLinks = $("imp-quicklinks");
  var importBrowserBtn = $("import-browser");
  var importStatus = $("import-status");
  var filesStatus = $("files-status");

  function selectedBrowser() {
    var id = browserSelect.value;
    for (var i = 0; i < detectedBrowsers.length; i++) {
      if (detectedBrowsers[i].id === id) return detectedBrowsers[i];
    }
    return null;
  }

  function updateImportButtonState() {
    var b = selectedBrowser();
    var anyChecked =
      (!impBookmarks.disabled && impBookmarks.checked) ||
      (!impHistory.disabled && impHistory.checked) ||
      (!impQuickLinks.disabled && impQuickLinks.checked);
    importBrowserBtn.disabled = !b || !anyChecked || importingBrowser;
  }

  function syncImportCheckboxes() {
    var b = selectedBrowser();
    if (!b) {
      impBookmarks.disabled = true;
      impHistory.disabled = true;
      impQuickLinks.disabled = true;
      updateImportButtonState();
      return;
    }
    var hasBm = b.hasBookmarks !== false;
    var hasHist = b.hasHistory !== false;
    impBookmarks.disabled = !hasBm;
    if (!hasBm) impBookmarks.checked = false;
    impHistory.disabled = !hasHist;
    if (!hasHist) impHistory.checked = false;
    impQuickLinks.disabled = !(hasBm || hasHist);
    if (!(hasBm || hasHist)) impQuickLinks.checked = false;
    if (!impBookmarks.checked && !impHistory.checked && !impQuickLinks.checked) {
      if (hasBm) impBookmarks.checked = true;
      else if (hasHist) impHistory.checked = true;
    }
    updateImportButtonState();
  }

  function renderBrowsers() {
    browserSelect.textContent = "";
    if (scanningBrowsers) {
      browserSelect.hidden = true;
      browsersHint.textContent = MB.t("settings.migration.detecting");
      scanBrowsersBtn.disabled = true;
      syncImportCheckboxes();
      return;
    }
    scanBrowsersBtn.disabled = false;
    if (!detectedBrowsers.length) {
      browserSelect.hidden = true;
      browsersHint.textContent = browsersScanned ? MB.t("settings.migration.noBrowsers") : "";
      syncImportCheckboxes();
      return;
    }
    detectedBrowsers.forEach(function (b) {
      var opt = document.createElement("option");
      opt.value = b.id;
      opt.textContent = b.profileName && b.profileName !== b.name ? b.name + " (" + b.profileName + ")" : b.name;
      browserSelect.appendChild(opt);
    });
    browserSelect.hidden = false;
    browsersHint.textContent = "";
    syncImportCheckboxes();
  }

  function scanInstalledBrowsers() {
    browsersScanned = true;
    scanningBrowsers = true;
    renderBrowsers();
    MB.send({ cmd: "detectBrowsers" });
  }

  scanBrowsersBtn.addEventListener("click", scanInstalledBrowsers);
  browserSelect.addEventListener("change", syncImportCheckboxes);
  $("import-kinds").addEventListener("change", updateImportButtonState);

  importBrowserBtn.addEventListener("click", function () {
    var b = selectedBrowser();
    if (!b || importingBrowser) return;
    pendingFileImport = null;
    importingBrowser = true;
    updateImportButtonState();
    importStatus.hidden = false;
    importStatus.className = "hint";
    importStatus.textContent = MB.t("settings.migration.importing");
    MB.send({
      cmd: "importFrom" + "Browser",
      browserId: b.id,
      bookmarks: !impBookmarks.disabled && impBookmarks.checked,
      history: !impHistory.disabled && impHistory.checked,
      quickLinks: !impQuickLinks.disabled && impQuickLinks.checked,
    });
  });

  function showFilesStatus(text, tone) {
    filesStatus.hidden = !text;
    filesStatus.className = "status-line" + (tone ? " " + tone : "");
    filesStatus.textContent = text || "";
  }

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
  // Site Scripts & Styles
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
  // Downloads folder & internal page links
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
  // About & Updates
  // ------------------------------------------------------------------

  var updateStatusEl = $("update-status");
  var updateDetailsEl = $("update-details");
  var updateNotesEl = $("update-notes");
  var checkUpdatesBtn = $("check-updates");

  function renderUpdateStatus() {
    var ver = MB.meta.version || "";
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
      updateStatusEl.textContent = MB.t("settings.about.upToDate", { version: ver });
      updateDetailsEl.hidden = true;
    } else if (updateState.status === "error") {
      updateStatusEl.className = "label error";
      updateStatusEl.textContent = MB.t("settings.about.updateError");
      updateDetailsEl.hidden = true;
    } else {
      updateStatusEl.textContent = MB.t("about.version", { version: ver });
      updateDetailsEl.hidden = true;
    }
  }

  checkUpdatesBtn.addEventListener("click", function () {
    updateState = { status: "checking", info: null };
    renderUpdateStatus();
    MB.send({ cmd: "checkForUpdates" });
  });

  $("update-download").addEventListener("click", function () {
    MB.send({ cmd: "openUpdateRelease" });
  });

  $("update-skip").addEventListener("click", function () {
    if (!updateState.info || !updateState.info.version) return;
    MB.send({ cmd: "skipUpdateVersion", version: updateState.info.version });
    updateState = { status: "idle", info: null };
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

  // Static About metadata.
  $("about-version").textContent = MB.meta.version || "";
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
    renderPageLinks();
    renderPausedSites();
    renderBrowsers();
    renderRules();
    renderUpdateStatus();
    renderStats();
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

    var err = msg.error || (Array.isArray(msg.errors) && msg.errors.length ? msg.errors.join("; ") : "");
    if (msg.ok === false || (err && msg.ok !== true)) {
      var failText = MB.t("settings.migration.importFailed", { error: err });
      if (kind === "html" || kind === "json" || kind === "portable") {
        showFilesStatus(failText, "error");
      } else {
        importStatus.hidden = false;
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

    var doneMsg = MB.t("settings.migration.importDone", {
      bookmarks: msg.bookmarksImported || 0,
      history: msg.historyImported || 0,
      links: msg.quickLinksAdded || 0,
    });
    importStatus.hidden = false;
    importStatus.className = "hint ok";
    importStatus.textContent = doneMsg;
    toast(doneMsg);
  }

  window.mbReceive = function (msg) {
    if (!msg) return;

    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }

    if (msg.type === "cleared") {
      toast(MB.t(msg.ok ? "settings.privacy.cleared" : "settings.privacy.clearFailed"));
      return;
    }

    if (msg.type === "browsers") {
      scanningBrowsers = false;
      detectedBrowsers = Array.isArray(msg.browsers) ? msg.browsers : [];
      renderBrowsers();
      return;
    }

    if (msg.type === "importResult") {
      handleImportResult(msg);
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
      if (st === "checking") {
        updateState = { status: "checking", info: null };
      } else if (st === "available" || st === "updateAvailable") {
        updateState = { status: "available", info: msg.info || null };
      } else if (st === "upToDate" || st === "up-to-date" || st === "notModified") {
        updateState = { status: "upToDate", info: null };
      } else if (st === "error") {
        updateState = { status: "error", info: null };
      } else if (msg.info && msg.info.version) {
        updateState = { status: "available", info: msg.info };
      } else {
        updateState = { status: "idle", info: null };
      }
      renderUpdateStatus();
      return;
    }

    if (msg.type !== "state") return;

    config = msg.config;
    if (config) {
      if (!config.appearance) config.appearance = {};
      if (!config.privacy) config.privacy = {};
      if (!config.updates) config.updates = { autoCheck: true };
      if (!config.downloads) config.downloads = { folder: "" };
      if (!config.search) config.search = { engine: "duckDuckGo", customUrl: "" };
    }

    MB.applyAppearance(config.appearance);
    renderTheme();
    renderAccent();
    renderLanguages();
    renderBindings();
    renderSearch();
    renderPausedSites();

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
        updateState = { status: "available", info: msg.update };
        renderUpdateStatus();
      } else if (updateState.status === "available") {
        updateState = { status: "idle", info: null };
        renderUpdateStatus();
      }
    }
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  showSection();
  MB.send({ cmd: "getState" });
})();
