// Clean New Tab page, drawn inside the chrome web view while the active tab
// is New Tab. Supports solid/ambient-gradient/custom-image backgrounds, optional
// minute-aligned clock, greeting, search box, drag-reorderable Quick Links,
// debounced local Quick Notes, and a lazily-mounted solid customization drawer.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var ICON_PLUS = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3.5v9M3.5 8h9"/></svg>';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';
  var ICON_SLIDERS = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 5h6.8M11.7 5h1.8M2.5 11h1.8M6.7 11h6.8"/><circle cx="10.5" cy="5" r="1.4"/><circle cx="5.5" cy="11" r="1.4"/></svg>';
  var ICON_PRIVATE = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M2 7.5h12M4.3 7.5 5.4 3.5h5.2l1.1 4M7.2 11.2h1.6"/><circle cx="5.2" cy="11.2" r="2"/><circle cx="10.8" cy="11.2" r="2"/></svg>';
  var MAX_WALLPAPER_BYTES = 8 * 1024 * 1024;

  var DEFAULT_PREFS = {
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

  var PRESETS = {
    minimal: { showClock: false, showGreeting: false, showSearch: true, showNotes: false, linksColumns: 4 },
    focus: { showClock: true, showGreeting: true, showSearch: true, showNotes: false, linksColumns: 4 },
    dashboard: { showClock: true, showGreeting: true, showSearch: true, showNotes: true, linksColumns: 6 },
  };

  var links = [];
  var prefs = Object.assign({}, DEFAULT_PREFS);
  var editing = false;
  var shown = false;
  var lastInfo = null;
  var lastPrivate = null;
  var lastWallpaperUrl = null;
  var lastNotes = "";
  var lastBgMode = null;
  var lastGradPreset = null;
  var lastDimVal = null;
  var lastGridCols = null;
  var lastGridMax = null;
  var lastShape = null;
  var clockTimer = null;
  var notesTimer = null;
  var notesDirty = false;
  var greetingTimer = null;
  var dimTimer = null;
  var dragIndex = -1;

  // Always-present lightweight skeleton elements.
  var ntpEl = $("ntp");
  var innerEl = $("ntp-inner");
  var bgEl = $("ntp-bg");
  var clockEl = $("ntp-clock");
  var greetingEl = $("ntp-greeting");
  var wordmarkEl = $("wordmark");
  var wordmarkTextEl = $("wordmark-text");
  var wordmarkVersionEl = $("wordmark-version");
  var searchEl = $("ntp-search");
  var queryEl = $("ntp-query");
  var clearEl = $("ntp-clear");
  var kbdEl = $("ntp-kbd");
  var linksHeaderEl = $("links-header");
  var linksEl = $("links");
  var editLinksBtn = $("edit-links");
  var cornerZoneEl = $("ntp-corner-zone");
  var customizeBtn = $("ntp-customize-btn");

  // Lazily-mounted subtrees (zero initial DOM cost on startup).
  var linkFormEl = null;
  var linkTitleEl = null;
  var linkUrlEl = null;
  var notesCardEl = null;
  var notesEl = null;
  var privateEl = null;
  var contextMenuEl = null;
  var drawerEl = null;
  var presetsEl = null;
  var gradientsBox = null;
  var imageControls = null;
  var wallpaperFileEl = null;
  var clearImageBtn = null;
  var imageDimEl = null;
  var dimValEl = null;
  var optClockEl = null;
  var clock24RowEl = null;
  var optClock24hEl = null;
  var optGreetingEl = null;
  var greetingInputEl = null;
  var optSearchEl = null;
  var optNotesEl = null;
  var optHideTriggerEl = null;

  function syncBrand() {
    wordmarkTextEl.textContent = MB.meta.appName || "";
    var ver = (MB.meta && (MB.meta.displayVersion || MB.meta.version)) || "";
    wordmarkVersionEl.textContent = ver;
    wordmarkVersionEl.hidden = !ver;
    if (kbdEl) kbdEl.textContent = MB.isMac ? "\u2318K" : "Ctrl+K";
  }

  syncBrand();

  function syncSearchClear() {
    if (clearEl) clearEl.hidden = queryEl.value.length === 0;
  }

  function normalizePrefs(raw) {
    var p = Object.assign({}, DEFAULT_PREFS, raw && typeof raw === "object" ? raw : {});
    if (p.backgroundMode !== "solid" && p.backgroundMode !== "gradient" && p.backgroundMode !== "image") {
      p.backgroundMode = "solid";
    }
    var preset = Number(p.gradientPreset);
    p.gradientPreset = (preset >= 0 && preset <= 3) ? Math.round(preset) : 0;
    p.hasWallpaper = !!p.hasWallpaper;
    var dim = Number(p.imageDim);
    p.imageDim = Number.isFinite(dim) ? Math.max(0, Math.min(85, Math.round(dim))) : 45;
    p.showClock = !!p.showClock;
    p.clock24h = p.clock24h !== false;
    p.showGreeting = !!p.showGreeting;
    p.greetingText = typeof p.greetingText === "string" ? p.greetingText.slice(0, 60) : "";
    p.showSearch = p.showSearch !== false;
    var cols = Number(p.linksColumns);
    p.linksColumns = (cols === 4 || cols === 6 || cols === 8) ? cols : 4;
    if (p.linksShape !== "rounded" && p.linksShape !== "square" && p.linksShape !== "circle") {
      p.linksShape = "rounded";
    }
    p.showNotes = !!p.showNotes;
    p.hideCustomizeTrigger = !!p.hideCustomizeTrigger;
    return p;
  }

  function cleanPrefs(p) {
    return {
      backgroundMode: p.backgroundMode,
      gradientPreset: p.gradientPreset,
      hasWallpaper: !!p.hasWallpaper,
      imageDim: p.imageDim,
      showClock: !!p.showClock,
      clock24h: !!p.clock24h,
      showGreeting: !!p.showGreeting,
      greetingText: p.greetingText,
      showSearch: !!p.showSearch,
      linksColumns: p.linksColumns,
      linksShape: p.linksShape,
      showNotes: !!p.showNotes,
      hideCustomizeTrigger: !!p.hideCustomizeTrigger,
    };
  }

  function savePrefs(patch) {
    prefs = normalizePrefs(Object.assign({}, prefs, patch));
    applyPrefs(prefs, lastInfo ? lastInfo.wallpaperUrl : null, false);
    syncDrawer();
    MB.send({ cmd: "saveNewTabPrefs", prefs: cleanPrefs(prefs) });
  }

  // ------------------------------------------------------------------
  // Lazy DOM builders (mounted strictly on first demand)
  // ------------------------------------------------------------------

  function ensureLinkForm() {
    if (linkFormEl) return linkFormEl;
    var form = document.createElement("form");
    form.className = "link-form";
    form.id = "link-form";
    form.autocomplete = "off";
    form.hidden = true;
    form.innerHTML =
      '<input class="field" id="link-title" type="text" maxlength="40" data-i18n-placeholder="newtab.linkTitle">' +
      '<input class="field" id="link-url" type="text" spellcheck="false" data-i18n-placeholder="newtab.linkUrlPlaceholder">' +
      '<button class="ghost-btn" type="button" id="link-cancel" data-i18n="newtab.cancel"></button>' +
      '<button class="primary-btn" type="submit" data-i18n="newtab.save"></button>';
    linksEl.insertAdjacentElement("afterend", form);
    MB.applyI18n(form);

    linkFormEl = form;
    linkTitleEl = form.querySelector("#link-title");
    linkUrlEl = form.querySelector("#link-url");
    var cancelBtn = form.querySelector("#link-cancel");

    form.addEventListener("submit", function (e) {
      e.preventDefault();
      var url = linkUrlEl.value.trim();
      if (!looksLikeUrl(url)) {
        linkUrlEl.classList.add("invalid");
        linkUrlEl.title = MB.t("newtab.invalidUrl");
        linkUrlEl.focus();
        return;
      }
      links.push({ title: linkTitleEl.value.trim(), url: url });
      saveLinks();
      closeForm();
      renderLinks();
    });
    cancelBtn.addEventListener("click", closeForm);
    linkUrlEl.addEventListener("input", function () { linkUrlEl.classList.remove("invalid"); });
    return linkFormEl;
  }

  function ensureNotesCard() {
    if (notesCardEl) return notesCardEl;
    var card = document.createElement("section");
    card.className = "ntp-notes";
    card.id = "ntp-notes-card";
    card.hidden = true;
    card.innerHTML =
      '<div class="ntp-notes-head"><span data-i18n="newtab.notesTitle"></span></div>' +
      '<textarea id="ntp-notes" class="ntp-notes-input" rows="4" maxlength="16384" data-i18n-placeholder="newtab.notesPlaceholder"></textarea>';
    innerEl.appendChild(card);
    MB.applyI18n(card);

    notesCardEl = card;
    notesEl = card.querySelector("#ntp-notes");
    notesEl.value = lastNotes;

    notesEl.addEventListener("input", function () {
      if (lastPrivate) return;
      notesDirty = true;
      lastNotes = notesEl.value;
      if (notesTimer !== null) clearTimeout(notesTimer);
      notesTimer = setTimeout(function () {
        notesTimer = null;
        notesDirty = false;
        MB.send({ cmd: "saveNotes", text: notesEl.value });
      }, 400);
    });
    notesEl.addEventListener("blur", flushNotesSave);
    return notesCardEl;
  }

  function ensurePrivateCard() {
    if (privateEl) return privateEl;
    var sec = document.createElement("section");
    sec.className = "ntp-private";
    sec.id = "ntp-private";
    sec.hidden = true;
    sec.innerHTML =
      '<div class="ntp-private-head">' +
        '<span class="ntp-private-icon" aria-hidden="true">' + ICON_PRIVATE + "</span>" +
        '<div><h2 class="ntp-private-title" data-i18n="newtab.privateTitle"></h2>' +
        '<p class="ntp-private-sub" data-i18n="newtab.privateSubtitle"></p></div>' +
      "</div>" +
      '<div class="ntp-private-grid">' +
        '<div class="ntp-private-col"><h3 data-i18n="newtab.privateProtectsTitle"></h3><p data-i18n="newtab.privateProtectsList"></p></div>' +
        '<div class="ntp-private-col"><h3 data-i18n="newtab.privateLimitsTitle"></h3><p data-i18n="newtab.privateLimitsList"></p></div>' +
      "</div>" +
      '<p class="ntp-private-strip" data-i18n="newtab.privateProtectionsActive"></p>';
    innerEl.appendChild(sec);
    MB.applyI18n(sec);
    privateEl = sec;
    return privateEl;
  }

  function ensureContextMenu() {
    if (contextMenuEl) return contextMenuEl;
    var menu = document.createElement("div");
    menu.id = "ntp-context-menu";
    menu.className = "ntp-context-menu";
    menu.setAttribute("role", "menu");
    menu.hidden = true;
    menu.innerHTML =
      '<button id="ntp-ctx-customize" class="ntp-context-item" type="button" role="menuitem">' +
        ICON_SLIDERS +
        '<span data-i18n="newtab.contextCustomize"></span>' +
      "</button>";
    ntpEl.appendChild(menu);
    MB.applyI18n(menu);
    contextMenuEl = menu;
    menu.querySelector("#ntp-ctx-customize").addEventListener("click", function () {
      closeContextMenu();
      openDrawer();
    });
    return contextMenuEl;
  }

  function ensureDrawer() {
    if (drawerEl) return drawerEl;
    var aside = document.createElement("aside");
    aside.id = "ntp-drawer";
    aside.className = "ntp-drawer";
    aside.hidden = true;
    aside.innerHTML =
      '<div class="ntp-drawer-head">' +
        '<h2 class="ntp-drawer-title" data-i18n="newtab.customize"></h2>' +
        '<button id="ntp-drawer-close" class="icon-btn" type="button" data-i18n-title="chrome.close">' + ICON_CLOSE + "</button>" +
      "</div>" +
      '<div class="ntp-drawer-body">' +
        '<section class="ntp-drawer-sec">' +
          '<div class="ntp-drawer-label" data-i18n="newtab.presetsLabel"></div>' +
          '<div id="ntp-presets" class="ntp-presets" role="group">' +
            '<button type="button" class="ntp-preset-btn" data-preset="minimal" data-i18n="newtab.presetMinimal"></button>' +
            '<button type="button" class="ntp-preset-btn" data-preset="focus" data-i18n="newtab.presetFocus"></button>' +
            '<button type="button" class="ntp-preset-btn" data-preset="dashboard" data-i18n="newtab.presetDashboard"></button>' +
          "</div>" +
        "</section>" +
        '<section class="ntp-drawer-sec">' +
          '<div class="ntp-drawer-label" data-i18n="newtab.background"></div>' +
          '<div class="ntp-seg" role="radiogroup">' +
            '<label><input type="radio" name="ntp-bg-mode" value="solid"><span data-i18n="newtab.bgSolid"></span></label>' +
            '<label><input type="radio" name="ntp-bg-mode" value="gradient"><span data-i18n="newtab.bgGradient"></span></label>' +
            '<label><input type="radio" name="ntp-bg-mode" value="image"><span data-i18n="newtab.bgImage"></span></label>' +
          "</div>" +
          '<div id="ntp-gradients" class="ntp-gradients" hidden>' +
            '<button type="button" class="ntp-grad-swatch" data-preset="0" aria-label="1"></button>' +
            '<button type="button" class="ntp-grad-swatch" data-preset="1" aria-label="2"></button>' +
            '<button type="button" class="ntp-grad-swatch" data-preset="2" aria-label="3"></button>' +
            '<button type="button" class="ntp-grad-swatch" data-preset="3" aria-label="4"></button>' +
          "</div>" +
          '<div id="ntp-image-controls" class="ntp-image-controls" hidden>' +
            '<input id="ntp-wallpaper-file" type="file" accept="image/*" hidden>' +
            '<div class="ntp-image-actions">' +
              '<button id="ntp-choose-image" class="drawer-btn" type="button" data-i18n="newtab.chooseImage"></button>' +
              '<button id="ntp-clear-image" class="drawer-btn ghost" type="button" data-i18n="newtab.clearImage" hidden></button>' +
            "</div>" +
            '<label class="ntp-range-row" id="ntp-dim-row">' +
              '<div class="ntp-range-head"><span data-i18n="newtab.imageDim"></span><span id="ntp-dim-val" class="ntp-range-val">45%</span></div>' +
              '<input id="ntp-image-dim" type="range" min="0" max="85" step="5" value="45">' +
            "</label>" +
          "</div>" +
        "</section>" +
        '<section class="ntp-drawer-sec">' +
          '<label class="ntp-toggle-row"><span data-i18n="newtab.showClock"></span><input id="ntp-opt-clock" class="switch" type="checkbox"></label>' +
          '<label class="ntp-toggle-row" id="ntp-clock24-row"><span data-i18n="newtab.clock24h"></span><input id="ntp-opt-clock24h" class="switch" type="checkbox"></label>' +
          '<label class="ntp-toggle-row"><span data-i18n="newtab.showGreeting"></span><input id="ntp-opt-greeting" class="switch" type="checkbox"></label>' +
          '<input id="ntp-greeting-input" class="drawer-field" type="text" maxlength="60" data-i18n-placeholder="newtab.greetingPlaceholder" hidden>' +
          '<label class="ntp-toggle-row"><span data-i18n="newtab.showSearch"></span><input id="ntp-opt-search" class="switch" type="checkbox"></label>' +
          '<label class="ntp-toggle-row"><span data-i18n="newtab.showNotes"></span><input id="ntp-opt-notes" class="switch" type="checkbox"></label>' +
        "</section>" +
        '<section class="ntp-drawer-sec">' +
          '<div class="ntp-drawer-label" data-i18n="newtab.linksColumns"></div>' +
          '<div class="ntp-seg" role="radiogroup">' +
            '<label><input type="radio" name="ntp-cols" value="4"><span>4</span></label>' +
            '<label><input type="radio" name="ntp-cols" value="6"><span>6</span></label>' +
            '<label><input type="radio" name="ntp-cols" value="8"><span>8</span></label>' +
          "</div>" +
          '<div class="ntp-drawer-label" data-i18n="newtab.linksShape"></div>' +
          '<div class="ntp-seg" role="radiogroup">' +
            '<label><input type="radio" name="ntp-shape" value="rounded"><span data-i18n="newtab.shapeRounded"></span></label>' +
            '<label><input type="radio" name="ntp-shape" value="square"><span data-i18n="newtab.shapeSquare"></span></label>' +
            '<label><input type="radio" name="ntp-shape" value="circle"><span data-i18n="newtab.shapeCircle"></span></label>' +
          "</div>" +
        "</section>" +
        '<section class="ntp-drawer-sec">' +
          '<label class="ntp-toggle-row">' +
            '<span class="ntp-toggle-copy">' +
              '<span data-i18n="newtab.customizeTriggerHide"></span>' +
              '<span class="ntp-toggle-hint" data-i18n="newtab.customizeTriggerHideHint"></span>' +
            "</span>" +
            '<input id="ntp-opt-hide-trigger" class="switch" type="checkbox">' +
          "</label>" +
        "</section>" +
      "</div>" +
      '<div class="ntp-drawer-foot">' +
        '<button id="ntp-open-settings" class="drawer-btn full" type="button" data-i18n="newtab.openAppearance"></button>' +
      "</div>";

    ntpEl.appendChild(aside);
    MB.applyI18n(aside);
    if (MB.initRanges) MB.initRanges(aside);

    drawerEl = aside;
    presetsEl = aside.querySelector("#ntp-presets");
    gradientsBox = aside.querySelector("#ntp-gradients");
    imageControls = aside.querySelector("#ntp-image-controls");
    wallpaperFileEl = aside.querySelector("#ntp-wallpaper-file");
    clearImageBtn = aside.querySelector("#ntp-clear-image");
    imageDimEl = aside.querySelector("#ntp-image-dim");
    dimValEl = aside.querySelector("#ntp-dim-val");
    optClockEl = aside.querySelector("#ntp-opt-clock");
    clock24RowEl = aside.querySelector("#ntp-clock24-row");
    optClock24hEl = aside.querySelector("#ntp-opt-clock24h");
    optGreetingEl = aside.querySelector("#ntp-opt-greeting");
    greetingInputEl = aside.querySelector("#ntp-greeting-input");
    optSearchEl = aside.querySelector("#ntp-opt-search");
    optNotesEl = aside.querySelector("#ntp-opt-notes");
    optHideTriggerEl = aside.querySelector("#ntp-opt-hide-trigger");

    aside.querySelector("#ntp-drawer-close").addEventListener("click", closeDrawer);

    presetsEl.addEventListener("click", function (e) {
      var btn = e.target.closest(".ntp-preset-btn");
      if (!btn) return;
      var spec = PRESETS[btn.dataset.preset];
      if (spec) savePrefs(spec);
    });

    aside.querySelectorAll('input[name="ntp-bg-mode"]').forEach(function (radio) {
      radio.addEventListener("change", function () {
        if (radio.checked) savePrefs({ backgroundMode: radio.value });
      });
    });

    gradientsBox.addEventListener("click", function (e) {
      var btn = e.target.closest(".ntp-grad-swatch");
      if (!btn) return;
      savePrefs({ backgroundMode: "gradient", gradientPreset: Number(btn.dataset.preset) || 0 });
    });

    aside.querySelector("#ntp-choose-image").addEventListener("click", function () {
      wallpaperFileEl.click();
    });

    wallpaperFileEl.addEventListener("change", function () {
      var file = wallpaperFileEl.files && wallpaperFileEl.files[0];
      wallpaperFileEl.value = "";
      if (!file || !/^image\//.test(file.type) || file.size > MAX_WALLPAPER_BYTES) return;
      var reader = new FileReader();
      reader.onload = function () {
        if (typeof reader.result === "string") {
          MB.send({ cmd: "setNewTabWallpaper", dataUrl: reader.result });
        }
      };
      reader.readAsDataURL(file);
    });

    clearImageBtn.addEventListener("click", function () {
      MB.send({ cmd: "clearNewTabWallpaper" });
    });

    imageDimEl.addEventListener("input", function () {
      var v = Math.max(0, Math.min(85, Math.round(Number(imageDimEl.value) || 0)));
      prefs.imageDim = v;
      if (MB.syncRange) MB.syncRange(imageDimEl);
      dimValEl.textContent = v + "%";
      if (!lastPrivate && prefs.backgroundMode === "image" && lastInfo && lastInfo.wallpaperUrl) {
        var dimStr = String(v / 100);
        if (lastDimVal !== dimStr) {
          lastDimVal = dimStr;
          ntpEl.style.setProperty("--ntp-dim", dimStr);
        }
      }
      clearTimeout(dimTimer);
      dimTimer = setTimeout(function () {
        MB.send({ cmd: "saveNewTabPrefs", prefs: cleanPrefs(prefs) });
      }, 180);
    });

    optClockEl.addEventListener("change", function () {
      savePrefs({ showClock: optClockEl.checked });
    });
    optClock24hEl.addEventListener("change", function () {
      savePrefs({ clock24h: optClock24hEl.checked });
    });
    optGreetingEl.addEventListener("change", function () {
      savePrefs({ showGreeting: optGreetingEl.checked });
    });

    greetingInputEl.addEventListener("input", function () {
      prefs.greetingText = greetingInputEl.value.slice(0, 60);
      renderGreeting(prefs, false);
      clearTimeout(greetingTimer);
      greetingTimer = setTimeout(function () {
        MB.send({ cmd: "saveNewTabPrefs", prefs: cleanPrefs(prefs) });
      }, 220);
    });

    optSearchEl.addEventListener("change", function () {
      savePrefs({ showSearch: optSearchEl.checked });
    });
    optNotesEl.addEventListener("change", function () {
      savePrefs({ showNotes: optNotesEl.checked });
    });
    optHideTriggerEl.addEventListener("change", function () {
      savePrefs({ hideCustomizeTrigger: optHideTriggerEl.checked });
    });

    aside.querySelectorAll('input[name="ntp-cols"]').forEach(function (radio) {
      radio.addEventListener("change", function () {
        if (radio.checked) savePrefs({ linksColumns: Number(radio.value) });
      });
    });

    aside.querySelectorAll('input[name="ntp-shape"]').forEach(function (radio) {
      radio.addEventListener("change", function () {
        if (radio.checked) savePrefs({ linksShape: radio.value });
      });
    });

    aside.querySelector("#ntp-open-settings").addEventListener("click", function () {
      closeDrawer();
      MB.send({ cmd: "openSettings" });
    });

    return drawerEl;
  }

  // ------------------------------------------------------------------
  // Clock & greeting (runs strictly while visible && enabled, aligned to minute)
  // ------------------------------------------------------------------

  function stopClock() {
    if (clockTimer !== null) {
      clearTimeout(clockTimer);
      clockTimer = null;
    }
  }

  function formatTime(date, use24h) {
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

  function renderGreeting(p, isPrivate, now) {
    var show = !isPrivate && !!p.showGreeting;
    greetingEl.hidden = !show;
    if (!show) return;
    var h = (now || new Date()).getHours();
    var key = h < 12 ? "newtab.greetingMorning" : h < 18 ? "newtab.greetingAfternoon" : "newtab.greetingEvening";
    var base = MB.t(key);
    var custom = p.greetingText.trim();
    var nextText = custom ? base + ", " + custom : base;
    if (greetingEl.textContent !== nextText) greetingEl.textContent = nextText;
  }

  function renderClockTick() {
    var now = new Date();
    var timeText = formatTime(now, prefs.clock24h);
    if (clockEl.textContent !== timeText) clockEl.textContent = timeText;
    if (prefs.showGreeting) renderGreeting(prefs, false, now);
  }

  function syncClock(p, isPrivate) {
    stopClock();
    var show = shown && !isPrivate && !!p.showClock;
    clockEl.hidden = !show;
    if (!show) return;
    renderClockTick();
    function scheduleNext() {
      var delay = 60000 - (Date.now() % 60000) + 20;
      clockTimer = setTimeout(function () {
        clockTimer = null;
        if (!shown || lastPrivate || !prefs.showClock) return;
        renderClockTick();
        scheduleNext();
      }, delay);
    }
    scheduleNext();
  }

  // ------------------------------------------------------------------
  // Background, grid layout & appearance prefs
  // ------------------------------------------------------------------

  function syncGridLayout() {
    var totalTiles = links.length + (links.length < 12 ? 1 : 0);
    var gridCols = (prefs.linksColumns === 4 && totalTiles === 5) ? 5 : prefs.linksColumns;
    var gridMax = gridCols === 5 ? "608px" : gridCols === 6 ? "732px" : gridCols === 8 ? "880px" : "580px";
    if (lastGridCols !== gridCols) {
      lastGridCols = gridCols;
      ntpEl.style.setProperty("--ntp-grid-cols", String(gridCols));
      ntpEl.dataset.cols = String(gridCols);
    }
    if (lastGridMax !== gridMax) {
      lastGridMax = gridMax;
      ntpEl.style.setProperty("--ntp-grid-max", gridMax);
    }
  }

  function applyBackground(p, wallpaperUrl, isPrivate) {
    var mode = isPrivate ? "solid" : p.backgroundMode;
    var hasImg = !isPrivate && mode === "image" && !!wallpaperUrl;
    var effectiveMode = (mode === "image" && !hasImg) ? "solid" : mode;
    if (lastBgMode !== effectiveMode) {
      lastBgMode = effectiveMode;
      ntpEl.dataset.bg = effectiveMode;
    }
    var gradStr = String(p.gradientPreset);
    if (lastGradPreset !== gradStr) {
      lastGradPreset = gradStr;
      ntpEl.dataset.grad = gradStr;
    }

    if (hasImg) {
      if (lastWallpaperUrl !== wallpaperUrl) {
        lastWallpaperUrl = wallpaperUrl;
        bgEl.style.backgroundImage = 'url("' + String(wallpaperUrl).replace(/["\\]/g, "\\$&") + '")';
      }
      var dimStr = String(p.imageDim / 100);
      if (lastDimVal !== dimStr) {
        lastDimVal = dimStr;
        ntpEl.style.setProperty("--ntp-dim", dimStr);
      }
    } else {
      if (lastWallpaperUrl !== null) {
        lastWallpaperUrl = null;
        bgEl.style.backgroundImage = "";
      }
      if (lastDimVal !== "0") {
        lastDimVal = "0";
        ntpEl.style.setProperty("--ntp-dim", "0");
      }
    }
  }

  function applyPrefs(p, wallpaperUrl, isPrivate) {
    applyBackground(p, wallpaperUrl, isPrivate);
    syncClock(p, isPrivate);
    renderGreeting(p, isPrivate);
    wordmarkEl.hidden = !isPrivate && (p.showClock || p.showGreeting);
    searchEl.hidden = !isPrivate && !p.showSearch;
    syncGridLayout();
    if (lastShape !== p.linksShape) {
      lastShape = p.linksShape;
      ntpEl.dataset.shape = p.linksShape;
    }
    var showNotes = !isPrivate && !!p.showNotes;
    if (showNotes) {
      ensureNotesCard();
      notesCardEl.hidden = false;
    } else if (notesCardEl) {
      notesCardEl.hidden = true;
    }
    cornerZoneEl.hidden = isPrivate || !!p.hideCustomizeTrigger;
  }

  // ------------------------------------------------------------------
  // Quick Links (+ drag-and-drop reorder)
  // ------------------------------------------------------------------

  function monoEl(link) {
    var mono = document.createElement("span");
    mono.className = "mono";
    var letter = document.createElement("span");
    letter.className = "mono-letter";
    letter.textContent = MB.monogram(link.title, link.url);
    mono.appendChild(letter);
    mono.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(link.url) || link.title)));
    if (link.favicon) {
      var img = document.createElement("img");
      img.alt = "";
      img.width = 36;
      img.height = 36;
      img.decoding = "async";
      img.loading = "lazy";
      img.addEventListener("load", function () { mono.classList.add("img-ok"); });
      img.addEventListener("error", function () { img.remove(); });
      img.src = link.favicon;
      mono.appendChild(img);
    }
    return mono;
  }

  function renderLinks() {
    syncGridLayout();
    var frag = document.createDocumentFragment();
    links.forEach(function (link, index) {
      var a = document.createElement("a");
      a.className = "link";
      a.href = link.url;
      a.title = link.url;
      a.draggable = true;
      var name = document.createElement("span");
      name.className = "name";
      name.textContent = link.title;
      a.appendChild(monoEl(link));
      a.appendChild(name);
      if (editing) {
        var remove = document.createElement("button");
        remove.className = "remove";
        remove.type = "button";
        remove.innerHTML = ICON_CLOSE;
        remove.title = MB.t("newtab.remove");
        remove.setAttribute("aria-label", MB.t("newtab.remove"));
        remove.addEventListener("click", function (e) {
          e.preventDefault();
          e.stopPropagation();
          links.splice(index, 1);
          saveLinks();
          renderLinks();
        });
        a.appendChild(remove);
      }
      a.addEventListener("dragstart", function (e) {
        dragIndex = index;
        a.classList.add("dragging");
        if (e.dataTransfer) {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", String(index));
        }
      });
      a.addEventListener("dragover", function (e) {
        if (dragIndex < 0 || dragIndex === index) return;
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
        a.classList.add("drag-over");
      });
      a.addEventListener("dragleave", function () {
        a.classList.remove("drag-over");
      });
      a.addEventListener("drop", function (e) {
        if (dragIndex < 0) return;
        e.preventDefault();
        a.classList.remove("drag-over");
        var from = dragIndex;
        dragIndex = -1;
        if (from === index || from >= links.length) return;
        var moved = links.splice(from, 1)[0];
        links.splice(index, 0, moved);
        saveLinks();
        renderLinks();
      });
      a.addEventListener("dragend", function () {
        dragIndex = -1;
        linksEl.querySelectorAll(".dragging, .drag-over").forEach(function (node) {
          node.classList.remove("dragging", "drag-over");
        });
      });
      a.addEventListener("click", function (e) {
        e.preventDefault();
        if (editing) return;
        MB.send({ cmd: "navigate", input: link.url });
      });
      a.addEventListener("auxclick", function (e) {
        if (e.button !== 1 || editing) return;
        e.preventDefault();
        MB.send({ cmd: "newTab", url: link.url });
      });
      frag.appendChild(a);
    });
    if (links.length < 12) {
      var add = document.createElement("button");
      add.type = "button";
      add.className = "link add";
      add.innerHTML = '<span class="mono">' + ICON_PLUS + '</span><span class="name"></span>';
      add.querySelector(".name").textContent = MB.t("newtab.addLink");
      add.addEventListener("click", openForm);
      frag.appendChild(add);
    }
    linksEl.textContent = "";
    linksEl.appendChild(frag);
    var editLabel = MB.t(editing ? "newtab.done" : "newtab.edit");
    if (editLinksBtn.textContent !== editLabel) editLinksBtn.textContent = editLabel;
    editLinksBtn.hidden = links.length === 0 && !editing;
  }

  function saveLinks() {
    MB.send({
      cmd: "saveQuickLinks",
      links: links.map(function (l) { return { title: l.title, url: l.url }; }),
    });
  }

  function openForm() {
    ensureLinkForm();
    linkFormEl.hidden = false;
    linkTitleEl.value = "";
    linkUrlEl.value = "";
    linkUrlEl.classList.remove("invalid");
    linkTitleEl.focus();
  }

  function closeForm() {
    if (linkFormEl) linkFormEl.hidden = true;
  }

  function looksLikeUrl(text) {
    return /^(https?:\/\/)?[^\s/?#]+\.[^\s/?#]{2,}([/?#]\S*)?$/i.test(text) || /^(https?:\/\/)?localhost(:\d+)?/i.test(text);
  }

  editLinksBtn.addEventListener("click", function () {
    editing = !editing;
    renderLinks();
  });

  // Search box interactions (submit, live clear button, interactive Ctrl+K/Cmd+K keycap).
  queryEl.addEventListener("input", syncSearchClear);

  if (clearEl) {
    clearEl.addEventListener("click", function () {
      queryEl.value = "";
      syncSearchClear();
      queryEl.focus();
    });
  }

  if (kbdEl) {
    kbdEl.addEventListener("click", function () {
      queryEl.focus();
      queryEl.select();
    });
  }

  searchEl.addEventListener("submit", function (e) {
    e.preventDefault();
    var q = queryEl.value.trim();
    if (!q) return;
    queryEl.value = "";
    syncSearchClear();
    MB.send({ cmd: "navigate", input: q });
  });

  // ------------------------------------------------------------------
  // Quick Notes (local plain text, debounced 400ms)
  // ------------------------------------------------------------------

  function flushNotesSave() {
    if (notesTimer !== null) {
      clearTimeout(notesTimer);
      notesTimer = null;
    }
    if (!notesDirty || !notesEl) return;
    notesDirty = false;
    MB.send({ cmd: "saveNotes", text: notesEl.value });
  }

  // ------------------------------------------------------------------
  // Live customization drawer & New Tab context menu (lazy-mounted)
  // ------------------------------------------------------------------

  function closeContextMenu() {
    if (!contextMenuEl) return;
    contextMenuEl.hidden = true;
    contextMenuEl.classList.remove("mb-pop-enter");
  }

  function openContextMenu(x, y) {
    if (lastPrivate) return;
    ensureContextMenu();
    contextMenuEl.classList.remove("mb-pop-enter");
    contextMenuEl.hidden = false;
    var rect = contextMenuEl.getBoundingClientRect();
    var w = rect.width || 190;
    var h = rect.height || 40;
    var left = Math.max(8, Math.min(x, window.innerWidth - w - 8));
    var top = Math.max(8, Math.min(y, window.innerHeight - h - 8));
    contextMenuEl.style.left = left + "px";
    contextMenuEl.style.top = top + "px";
    void contextMenuEl.offsetWidth;
    contextMenuEl.classList.add("mb-pop-enter");
  }

  function openDrawer() {
    if (lastPrivate) return;
    closeContextMenu();
    ensureDrawer();
    syncDrawer();
    drawerEl.classList.remove("mb-pop-enter");
    drawerEl.hidden = false;
    void drawerEl.offsetWidth;
    drawerEl.classList.add("mb-pop-enter");
    cornerZoneEl.classList.add("drawer-open");
  }

  function closeDrawer() {
    if (!drawerEl) return;
    drawerEl.hidden = true;
    drawerEl.classList.remove("mb-pop-enter");
    cornerZoneEl.classList.remove("drawer-open");
  }

  function matchesPreset(p, preset) {
    return (
      !!p.showClock === preset.showClock &&
      !!p.showGreeting === preset.showGreeting &&
      !!p.showSearch === preset.showSearch &&
      !!p.showNotes === preset.showNotes &&
      Number(p.linksColumns) === preset.linksColumns
    );
  }

  function syncDrawer() {
    if (!drawerEl) return;
    presetsEl.querySelectorAll(".ntp-preset-btn").forEach(function (btn) {
      var spec = PRESETS[btn.dataset.preset];
      btn.classList.toggle("active", !!(spec && matchesPreset(prefs, spec)));
    });
    drawerEl.querySelectorAll('input[name="ntp-bg-mode"]').forEach(function (r) {
      r.checked = r.value === prefs.backgroundMode;
    });
    gradientsBox.hidden = prefs.backgroundMode !== "gradient";
    gradientsBox.querySelectorAll(".ntp-grad-swatch").forEach(function (btn) {
      btn.classList.toggle("active", Number(btn.dataset.preset) === prefs.gradientPreset);
    });
    imageControls.hidden = prefs.backgroundMode !== "image";
    clearImageBtn.hidden = !prefs.hasWallpaper;
    imageDimEl.value = String(prefs.imageDim);
    if (MB.syncRange) MB.syncRange(imageDimEl);
    dimValEl.textContent = prefs.imageDim + "%";
    optClockEl.checked = prefs.showClock;
    clock24RowEl.classList.toggle("disabled", !prefs.showClock);
    optClock24hEl.disabled = !prefs.showClock;
    optClock24hEl.checked = prefs.clock24h;
    optGreetingEl.checked = prefs.showGreeting;
    greetingInputEl.hidden = !prefs.showGreeting;
    if (document.activeElement !== greetingInputEl) greetingInputEl.value = prefs.greetingText;
    optSearchEl.checked = prefs.showSearch;
    optNotesEl.checked = prefs.showNotes;
    optHideTriggerEl.checked = !!prefs.hideCustomizeTrigger;
    drawerEl.querySelectorAll('input[name="ntp-cols"]').forEach(function (r) {
      r.checked = Number(r.value) === prefs.linksColumns;
    });
    drawerEl.querySelectorAll('input[name="ntp-shape"]').forEach(function (r) {
      r.checked = r.value === prefs.linksShape;
    });
  }

  customizeBtn.addEventListener("click", function () {
    if (lastPrivate) return;
    if (!drawerEl || drawerEl.hidden) openDrawer();
    else closeDrawer();
  });

  ntpEl.addEventListener("contextmenu", function (e) {
    if (e.target.closest("input, textarea, a, .link, .ql-card, #ntp-drawer, #ntp-context-menu, #link-form, #ntp-corner-zone")) {
      closeContextMenu();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    closeContextMenu();
    MB.send({ cmd: "newTabContextMenu", x: e.clientX, y: e.clientY });
  });

  document.addEventListener("mousedown", function (e) {
    if (contextMenuEl && !contextMenuEl.hidden && !contextMenuEl.contains(e.target)) {
      closeContextMenu();
    }
    if (!drawerEl || drawerEl.hidden) return;
    if (
      drawerEl.contains(e.target) ||
      customizeBtn.contains(e.target) ||
      (contextMenuEl && contextMenuEl.contains(e.target))
    ) {
      return;
    }
    closeDrawer();
  });

  window.addEventListener("blur", function () {
    closeContextMenu();
  });

  window.addEventListener("keydown", function (e) {
    if (shown) {
      var mod = MB.isMac ? e.metaKey : e.ctrlKey;
      if (mod && !e.altKey && !e.shiftKey && ((e.key && e.key.toLowerCase() === "k") || e.code === "KeyK")) {
        if (!searchEl.hidden) {
          e.preventDefault();
          e.stopPropagation();
          queryEl.focus();
          queryEl.select();
          return;
        }
      }
    }
    if (e.key === "Escape") {
      if (contextMenuEl && !contextMenuEl.hidden) {
        e.preventDefault();
        e.stopPropagation();
        closeContextMenu();
        return;
      }
      if (drawerEl && !drawerEl.hidden) {
        e.preventDefault();
        e.stopPropagation();
        closeDrawer();
      }
    }
  });

  function sameLinks(a, b) {
    if (a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i].url !== b[i].url || a[i].title !== b[i].title || a[i].favicon !== b[i].favicon) return false;
    }
    return true;
  }

  window.mbNtp = {
    render: function (info) {
      if (!info) {
        if (shown) {
          flushNotesSave();
          stopClock();
          ntpEl.hidden = true;
          shown = false;
          editing = false;
          lastInfo = null;
          lastPrivate = null;
          lastWallpaperUrl = null;
          bgEl.style.backgroundImage = "";
          closeForm();
          closeContextMenu();
          closeDrawer();
        }
        return;
      }
      lastInfo = info;
      var isPrivate = !!info.isPrivate;
      var wasShown = shown;
      var modeChanged = !shown || lastPrivate !== isPrivate;
      lastPrivate = isPrivate;
      prefs = normalizePrefs(info.prefs);

      if (!wasShown) {
        ntpEl.hidden = false;
        shown = true;
        queryEl.value = "";
        syncSearchClear();
      }

      if (modeChanged) {
        linksHeaderEl.hidden = isPrivate;
        linksEl.hidden = isPrivate;
        if (isPrivate) {
          ensurePrivateCard();
          privateEl.hidden = false;
          editing = false;
          closeForm();
          closeContextMenu();
          closeDrawer();
        } else if (privateEl) {
          privateEl.hidden = true;
        }
        cornerZoneEl.hidden = isPrivate || !!prefs.hideCustomizeTrigger;
      }

      applyPrefs(prefs, info.wallpaperUrl || null, isPrivate);

      if (!isPrivate) {
        var next = Array.isArray(info.quickLinks) ? info.quickLinks.slice() : [];
        if (modeChanged || !sameLinks(next, links)) {
          links = next;
          renderLinks();
        }
        var incomingNotes = typeof info.notes === "string" ? info.notes : "";
        lastNotes = incomingNotes;
        if (notesEl && !notesDirty && document.activeElement !== notesEl && notesEl.value !== incomingNotes) {
          notesEl.value = incomingNotes;
        }
        if (drawerEl && !drawerEl.hidden) syncDrawer();
      }
    },
    openCustomize: function () {
      if (!shown || lastPrivate) return;
      openDrawer();
    },
    refreshLocale: function () {
      syncBrand();
      if (!shown || !lastInfo) return;
      if (!lastInfo.isPrivate) {
        renderLinks();
        renderGreeting(prefs, false);
        if (prefs.showClock) renderClockTick();
      }
    },
  };
})();
