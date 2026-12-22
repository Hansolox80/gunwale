// Clean New Tab page, drawn inside the chrome web view while the active tab
// is New Tab. Supports solid/ambient-gradient/custom-image backgrounds, optional
// minute-aligned clock, greeting, search box, drag-reorderable Quick Links,
// debounced local Quick Notes, and a discreet solid customization drawer.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var ICON_PLUS = '<svg class="icon" viewBox="0 0 16 16"><path d="M8 3.5v9M3.5 8h9"/></svg>';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';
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
  var clockTimer = null;
  var notesTimer = null;
  var notesDirty = false;
  var greetingTimer = null;
  var dimTimer = null;
  var dragIndex = -1;

  var ntpEl = $("ntp");
  var bgEl = $("ntp-bg");
  var clockEl = $("ntp-clock");
  var greetingEl = $("ntp-greeting");
  var wordmarkEl = $("wordmark");
  var wordmarkTextEl = $("wordmark-text");
  var searchEl = $("ntp-search");
  var queryEl = $("ntp-query");
  var linksHeaderEl = $("links-header");
  var linksEl = $("links");
  var editLinksBtn = $("edit-links");
  var linkFormEl = $("link-form");
  var linkTitleEl = $("link-title");
  var linkUrlEl = $("link-url");
  var notesCardEl = $("ntp-notes-card");
  var notesEl = $("ntp-notes");
  var privateEl = $("ntp-private");
  var cornerZoneEl = $("ntp-corner-zone");
  var customizeBtn = $("ntp-customize-btn");
  var contextMenuEl = $("ntp-context-menu");
  var ctxCustomizeBtn = $("ntp-ctx-customize");
  var drawerEl = $("ntp-drawer");
  var drawerCloseBtn = $("ntp-drawer-close");
  var presetsEl = $("ntp-presets");
  var gradientsBox = $("ntp-gradients");
  var imageControls = $("ntp-image-controls");
  var wallpaperFileEl = $("ntp-wallpaper-file");
  var chooseImageBtn = $("ntp-choose-image");
  var clearImageBtn = $("ntp-clear-image");
  var imageDimEl = $("ntp-image-dim");
  var dimValEl = $("ntp-dim-val");
  var optClockEl = $("ntp-opt-clock");
  var clock24RowEl = $("ntp-clock24-row");
  var optClock24hEl = $("ntp-opt-clock24h");
  var optGreetingEl = $("ntp-opt-greeting");
  var greetingInputEl = $("ntp-greeting-input");
  var optSearchEl = $("ntp-opt-search");
  var optNotesEl = $("ntp-opt-notes");
  var optHideTriggerEl = $("ntp-opt-hide-trigger");
  var openSettingsBtn = $("ntp-open-settings");

  wordmarkTextEl.textContent = MB.meta.appName || "";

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
    greetingEl.textContent = custom ? base + ", " + custom : base;
  }

  function renderClockTick() {
    var now = new Date();
    clockEl.textContent = formatTime(now, prefs.clock24h);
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
  // Background & appearance prefs
  // ------------------------------------------------------------------

  function applyBackground(p, wallpaperUrl, isPrivate) {
    var mode = isPrivate ? "solid" : p.backgroundMode;
    var hasImg = !isPrivate && mode === "image" && !!wallpaperUrl;
    var effectiveMode = (mode === "image" && !hasImg) ? "solid" : mode;
    ntpEl.dataset.bg = effectiveMode;
    ntpEl.dataset.grad = String(p.gradientPreset);

    if (hasImg) {
      if (lastWallpaperUrl !== wallpaperUrl) {
        lastWallpaperUrl = wallpaperUrl;
        bgEl.style.backgroundImage = 'url("' + String(wallpaperUrl).replace(/["\\]/g, "\\$&") + '")';
      }
      ntpEl.style.setProperty("--ntp-dim", String(p.imageDim / 100));
    } else {
      if (lastWallpaperUrl !== null) {
        lastWallpaperUrl = null;
        bgEl.style.backgroundImage = "";
      }
      ntpEl.style.setProperty("--ntp-dim", "0");
    }
  }

  function applyPrefs(p, wallpaperUrl, isPrivate) {
    applyBackground(p, wallpaperUrl, isPrivate);
    syncClock(p, isPrivate);
    renderGreeting(p, isPrivate);
    wordmarkEl.hidden = !isPrivate && (p.showClock || p.showGreeting);
    searchEl.hidden = !isPrivate && !p.showSearch;
    ntpEl.style.setProperty("--ntp-cols", String(p.linksColumns));
    ntpEl.dataset.shape = p.linksShape;
    notesCardEl.hidden = isPrivate || !p.showNotes;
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
      img.decoding = "async";
      img.addEventListener("load", function () { mono.classList.add("img-ok"); });
      img.addEventListener("error", function () { img.remove(); });
      img.src = link.favicon;
      mono.appendChild(img);
    }
    return mono;
  }

  function renderLinks() {
    linksEl.textContent = "";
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
      linksEl.appendChild(a);
    });
    if (links.length < 12) {
      var add = document.createElement("button");
      add.type = "button";
      add.className = "link add";
      add.innerHTML = '<span class="mono">' + ICON_PLUS + '</span><span class="name"></span>';
      add.querySelector(".name").textContent = MB.t("newtab.addLink");
      add.addEventListener("click", openForm);
      linksEl.appendChild(add);
    }
    editLinksBtn.textContent = MB.t(editing ? "newtab.done" : "newtab.edit");
    editLinksBtn.hidden = links.length === 0 && !editing;
  }

  function saveLinks() {
    MB.send({
      cmd: "saveQuickLinks",
      links: links.map(function (l) { return { title: l.title, url: l.url }; }),
    });
  }

  function openForm() {
    linkFormEl.hidden = false;
    linkTitleEl.value = "";
    linkUrlEl.value = "";
    linkUrlEl.classList.remove("invalid");
    linkTitleEl.focus();
  }

  function closeForm() {
    linkFormEl.hidden = true;
  }

  function looksLikeUrl(text) {
    return /^(https?:\/\/)?[^\s/?#]+\.[^\s/?#]{2,}([/?#]\S*)?$/i.test(text) || /^(https?:\/\/)?localhost(:\d+)?/i.test(text);
  }

  linkFormEl.addEventListener("submit", function (e) {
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

  $("link-cancel").addEventListener("click", closeForm);
  linkUrlEl.addEventListener("input", function () { linkUrlEl.classList.remove("invalid"); });

  editLinksBtn.addEventListener("click", function () {
    editing = !editing;
    renderLinks();
  });

  searchEl.addEventListener("submit", function (e) {
    e.preventDefault();
    var q = queryEl.value.trim();
    if (!q) return;
    queryEl.value = "";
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
    if (!notesDirty) return;
    notesDirty = false;
    MB.send({ cmd: "saveNotes", text: notesEl.value });
  }

  notesEl.addEventListener("input", function () {
    if (lastPrivate) return;
    notesDirty = true;
    if (notesTimer !== null) clearTimeout(notesTimer);
    notesTimer = setTimeout(function () {
      notesTimer = null;
      notesDirty = false;
      MB.send({ cmd: "saveNotes", text: notesEl.value });
    }, 400);
  });

  notesEl.addEventListener("blur", flushNotesSave);

  // ------------------------------------------------------------------
  // Live customization drawer & New Tab context menu
  // ------------------------------------------------------------------

  function closeContextMenu() {
    contextMenuEl.hidden = true;
    contextMenuEl.classList.remove("mb-pop-enter");
  }

  function openContextMenu(x, y) {
    if (lastPrivate) return;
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
    syncDrawer();
    drawerEl.classList.remove("mb-pop-enter");
    drawerEl.hidden = false;
    void drawerEl.offsetWidth;
    drawerEl.classList.add("mb-pop-enter");
    cornerZoneEl.classList.add("drawer-open");
  }

  function closeDrawer() {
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
    presetsEl.querySelectorAll(".ntp-preset-btn").forEach(function (btn) {
      var spec = PRESETS[btn.dataset.preset];
      btn.classList.toggle("active", !!(spec && matchesPreset(prefs, spec)));
    });
    document.querySelectorAll('input[name="ntp-bg-mode"]').forEach(function (r) {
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
    document.querySelectorAll('input[name="ntp-cols"]').forEach(function (r) {
      r.checked = Number(r.value) === prefs.linksColumns;
    });
    document.querySelectorAll('input[name="ntp-shape"]').forEach(function (r) {
      r.checked = r.value === prefs.linksShape;
    });
  }

  customizeBtn.addEventListener("click", function () {
    if (lastPrivate) return;
    if (drawerEl.hidden) openDrawer();
    else closeDrawer();
  });

  drawerCloseBtn.addEventListener("click", closeDrawer);

  ntpEl.addEventListener("contextmenu", function (e) {
    if (lastPrivate) return;
    if (e.target.closest("input, textarea, a, .link, #ntp-drawer, #ntp-context-menu, #link-form, #ntp-corner-zone")) {
      closeContextMenu();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    openContextMenu(e.clientX, e.clientY);
  });

  ctxCustomizeBtn.addEventListener("click", function () {
    closeContextMenu();
    openDrawer();
  });

  document.addEventListener("mousedown", function (e) {
    if (!contextMenuEl.hidden && !contextMenuEl.contains(e.target)) {
      closeContextMenu();
    }
    if (drawerEl.hidden) return;
    if (drawerEl.contains(e.target) || customizeBtn.contains(e.target) || contextMenuEl.contains(e.target)) return;
    closeDrawer();
  });

  window.addEventListener("blur", function () {
    closeContextMenu();
  });

  window.addEventListener("keydown", function (e) {
    if (e.key === "Escape") {
      if (!contextMenuEl.hidden) {
        e.preventDefault();
        e.stopPropagation();
        closeContextMenu();
        return;
      }
      if (!drawerEl.hidden) {
        e.preventDefault();
        e.stopPropagation();
        closeDrawer();
      }
    }
  });

  presetsEl.addEventListener("click", function (e) {
    var btn = e.target.closest(".ntp-preset-btn");
    if (!btn) return;
    var spec = PRESETS[btn.dataset.preset];
    if (spec) savePrefs(spec);
  });

  document.querySelectorAll('input[name="ntp-bg-mode"]').forEach(function (radio) {
    radio.addEventListener("change", function () {
      if (radio.checked) savePrefs({ backgroundMode: radio.value });
    });
  });

  gradientsBox.addEventListener("click", function (e) {
    var btn = e.target.closest(".ntp-grad-swatch");
    if (!btn) return;
    savePrefs({ backgroundMode: "gradient", gradientPreset: Number(btn.dataset.preset) || 0 });
  });

  chooseImageBtn.addEventListener("click", function () { wallpaperFileEl.click(); });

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
      ntpEl.style.setProperty("--ntp-dim", String(v / 100));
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

  document.querySelectorAll('input[name="ntp-cols"]').forEach(function (radio) {
    radio.addEventListener("change", function () {
      if (radio.checked) savePrefs({ linksColumns: Number(radio.value) });
    });
  });

  document.querySelectorAll('input[name="ntp-shape"]').forEach(function (radio) {
    radio.addEventListener("change", function () {
      if (radio.checked) savePrefs({ linksShape: radio.value });
    });
  });

  openSettingsBtn.addEventListener("click", function () {
    closeDrawer();
    MB.send({ cmd: "openSettings" });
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
      }

      if (modeChanged) {
        linksHeaderEl.hidden = isPrivate;
        linksEl.hidden = isPrivate;
        privateEl.hidden = !isPrivate;
        cornerZoneEl.hidden = isPrivate || !!prefs.hideCustomizeTrigger;
        if (isPrivate) {
          editing = false;
          closeForm();
          closeContextMenu();
          closeDrawer();
        }
      }

      applyPrefs(prefs, info.wallpaperUrl || null, isPrivate);

      if (!isPrivate) {
        var next = Array.isArray(info.quickLinks) ? info.quickLinks.slice() : [];
        if (modeChanged || !sameLinks(next, links)) {
          links = next;
          renderLinks();
        }
        var incomingNotes = typeof info.notes === "string" ? info.notes : "";
        if (!notesDirty && document.activeElement !== notesEl && notesEl.value !== incomingNotes) {
          notesEl.value = incomingNotes;
        }
        if (!drawerEl.hidden) syncDrawer();
      }
    },
    refreshLocale: function () {
      wordmarkTextEl.textContent = MB.meta.appName || "";
      if (!shown || !lastInfo) return;
      if (!lastInfo.isPrivate) {
        renderLinks();
        renderGreeting(prefs, false);
        if (prefs.showClock) renderClockTick();
      }
    },
  };
})();
