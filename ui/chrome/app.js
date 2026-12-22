// Top bar controller. Renders the state pushed by Rust (window.mb.update)
// and turns clicks and keys into IPC commands. No framework, no build step.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var els = {
    top: $("top"),
    bar: $("bar"),
    tabRow: $("tab-row"),
    toolRow: $("tool-row"),
    tabs: $("tabs"),
    newTab: $("new-tab"),
    sidebarToggle: $("sidebar-toggle"),
    sidebar: $("sidebar"),
    sidebarScroll: $("sidebar-scroll"),
    sidebarFooter: $("sidebar-footer"),
    sidebarResizer: $("sidebar-resizer"),
    navGroup: $("nav-group"),
    back: $("back"),
    forward: $("forward"),
    reload: $("reload"),
    home: $("home"),
    settings: $("settings"),
    omnibox: $("omnibox"),
    address: $("address"),
    security: $("security"),
    zoom: $("zoom"),
    shield: $("shield"),
    shieldCount: $("shield-count"),
    star: $("star"),
    tabSearch: $("tab-search"),
    downloads: $("downloads"),
    ring: document.querySelector("#downloads .ring circle"),
    bookmarksBar: $("bookmarks-bar"),
    statusPills: $("status-pills"),
    privateBadge: $("private-badge"),
    splitControls: $("split-controls"),
    splitSwap: $("split-swap"),
    splitClose: $("split-close"),
    splitDropCue: $("split-drop-cue"),
    energyIndicator: $("energy-indicator"),
    newPrivate: $("new-private"),
    sidePanelBtn: $("side-panel-btn"),
    updatePill: $("update-pill"),
    updateOpen: $("update-open"),
    updateDismiss: $("update-dismiss"),
    sleep: $("sleep-indicator"),
    sleepCount: $("sleep-count"),
    windowControls: $("window-controls"),
    winMin: $("win-min"),
    winMax: $("win-max"),
    winClose: $("win-close"),
    progress: $("progress-fill"),
    spacer: $("tab-spacer"),
    toolSpacerLeft: $("tool-spacer-left"),
    toolSpacerRight: $("tool-spacer-right"),
  };

  var state = null;
  var tabEls = new Map();
  var groupChipEls = new Map();
  var renamingGroupId = null;
  var hoverTimer = null;
  var hoverOpen = false;
  var hoverTabId = null;
  var lastLoading = { id: null, loading: false };
  var lastActiveId = null;
  var lastChromeH = null;
  var lastFullscreen = null;
  var lastMaximized = null;
  var lastPrivate = null;
  var lastLayoutMode = null;
  var lastSidebarCollapsed = null;
  var lastSidebarWidth = null;
  var lastMacPad = null;
  var lastTabsLayoutKey = "";
  var lastWindowWidth = window.innerWidth;
  var lastUpdateVersion = null;
  var lastTitlebarMetrics = null;
  var metricsTimer = null;
  var barKey = "";
  var resizeTimer = null;
  var suggestTimer = null;
  var progressCleanupTimer = null;
  var winDrag = null;
  var sidebarDrag = null;
  var lastXButtonAt = 0;
  // Address bar suggestions (list owned by Rust, highlighted index here).
  var suggestions = [];
  var selected = -1;
  var typed = "";
  var blurTimer = null;

  var ICON_INTERNAL_LOGO = '<img class="internal-logo" src="/assets/logo-32.png" width="16" height="16" decoding="async" alt="">';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';
  var ICON_SOUND = '<svg class="icon" viewBox="0 0 16 16"><path d="M3 6.2h2.2L8.5 3.5v9L5.2 9.8H3Z"/><path d="M10.6 5.6a3.4 3.4 0 0 1 0 4.8M12.3 4a5.6 5.6 0 0 1 0 8"/></svg>';
  var ICON_MUTED = '<svg class="icon" viewBox="0 0 16 16"><path d="M3 6.2h2.2L8.5 3.5v9L5.2 9.8H3Z"/><path d="m10.5 6.3 3.2 3.4m0-3.4-3.2 3.4"/></svg>';
  var RING = 53.4;

  MB.applyI18n();

  // ------------------------------------------------------------------
  // Icons: favicon over a monogram, faded in, never shifting the layout
  // ------------------------------------------------------------------

  function renderIcon(iconEl, item, loading) {
    var internal = MB.isInternal(item.url);
    var kind = loading ? "loading" : internal ? "internal" : "site";
    var letter = MB.monogram(item.title, item.url);
    var key = kind + ":" + letter + ":" + (kind === "site" ? item.favicon || "" : "");
    if (iconEl.dataset.key === key) return;
    iconEl.dataset.key = key;
    iconEl.className = "tab-icon " + kind;
    iconEl.textContent = "";
    if (kind === "loading") {
      iconEl.innerHTML = '<span class="spinner"></span>';
      return;
    }
    if (kind === "internal") {
      iconEl.innerHTML = ICON_INTERNAL_LOGO;
      return;
    }
    var mono = document.createElement("span");
    mono.className = "mono-letter";
    mono.textContent = letter;
    iconEl.appendChild(mono);
    iconEl.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(item.url) || letter)));
    if (item.favicon) {
      var img = document.createElement("img");
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("load", function () {
        iconEl.classList.add("has-img", "img-ok");
        img.classList.add("ready");
      });
      img.addEventListener("error", function () { img.remove(); });
      img.src = item.favicon;
      iconEl.appendChild(img);
    }
  }

  // ------------------------------------------------------------------
  // Tabs
  // ------------------------------------------------------------------

  function displayTitle(tab) {
    if (tab.title) return tab.title;
    if (MB.isInternal(tab.url) || !tab.url) return MB.t("chrome.untitled");
    return MB.hostOf(tab.url) || tab.url;
  }

  function createTabEl(id) {
    var el = document.createElement("div");
    el.className = "tab";
    el.setAttribute("role", "tab");
    el.dataset.id = String(id);
    el.innerHTML =
      '<span class="tab-icon"></span><span class="tab-title"></span>' +
      '<button class="tab-audio" tabindex="-1" hidden></button>' +
      '<button class="tab-close" tabindex="-1">' + ICON_CLOSE + "</button>";
    el._icon = el.children[0];
    el._title = el.children[1];
    el._audio = el.children[2];
    el._close = el.children[3];
    var closeLabel = MB.t("chrome.closeTab");
    el._close.setAttribute("title", closeLabel);
    el._close.setAttribute("aria-label", closeLabel);
    return el;
  }

  function renderAudio(btn, tab) {
    var show = !!(tab.audio || tab.muted);
    btn.hidden = !show;
    if (!show) return;
    var key = tab.muted ? "muted" : "sound";
    if (btn.dataset.key !== key) {
      btn.dataset.key = key;
      btn.innerHTML = tab.muted ? ICON_MUTED : ICON_SOUND;
      btn.classList.toggle("muted", !!tab.muted);
      var label = MB.t(tab.muted ? "chrome.muted" : "chrome.playingAudio");
      btn.title = label;
      btn.setAttribute("aria-label", label);
    }
  }

  function createGroupChipEl(id) {
    var el = document.createElement("div");
    el.className = "tab-group-chip";
    el.setAttribute("role", "button");
    el.dataset.groupId = String(id);
    el.innerHTML =
      '<span class="tab-group-dot" aria-hidden="true"></span>' +
      '<span class="tab-group-label"></span>' +
      '<span class="tab-group-count" hidden></span>';
    el._dot = el.children[0];
    el._label = el.children[1];
    el._count = el.children[2];
    return el;
  }

  function startGroupRename(groupId) {
    if (!state || !Array.isArray(state.groups)) return;
    var chipEl = groupChipEls.get(groupId);
    if (!chipEl || chipEl.classList.contains("renaming")) return;
    var group = null;
    for (var i = 0; i < state.groups.length; i++) {
      if (state.groups[i].id === groupId) {
        group = state.groups[i];
        break;
      }
    }
    if (!group) return;
    renamingGroupId = groupId;
    chipEl.classList.add("renaming");
    chipEl._label.hidden = true;
    var input = document.createElement("input");
    input.type = "text";
    input.className = "tab-group-rename";
    input.maxLength = 40;
    input.value = group.name || "";
    input.placeholder = MB.t("tabs.renameGroup");
    chipEl.insertBefore(input, chipEl._count);
    var done = false;
    function finish(commit) {
      if (done) return;
      done = true;
      renamingGroupId = null;
      var nextName = input.value.trim();
      input.remove();
      chipEl._label.hidden = false;
      chipEl.classList.remove("renaming");
      if (commit && nextName !== (group.name || "")) {
        MB.send({ cmd: "renameTabGroup", id: groupId, name: nextName });
      }
    }
    input.addEventListener("keydown", function (e) {
      if (e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        finish(true);
      } else if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        finish(false);
      }
    });
    input.addEventListener("blur", function () { finish(true); });
    input.focus();
    input.select();
  }

  function renderTabs() {
    var seen = new Set();
    var seenGroups = new Set();
    var groupsById = new Map();
    var memberCounts = new Map();
    if (Array.isArray(state.groups)) {
      for (var gi = 0; gi < state.groups.length; gi++) {
        groupsById.set(state.groups[gi].id, state.groups[gi]);
      }
    }
    for (var ti = 0; ti < state.tabs.length; ti++) {
      var tgid = state.tabs[ti].groupId;
      if (tgid != null && groupsById.has(tgid)) {
        memberCounts.set(tgid, (memberCounts.get(tgid) || 0) + 1);
      }
    }
    var split = state.split || null;
    var prev = null;
    var layoutParts = [
      String(state.tabs.length),
      String(state.activeId),
      String(lastWindowWidth),
      state.appearance.layout || "",
      state.appearance.density || "",
    ];
    state.tabs.forEach(function (tab) {
      var group = (tab.groupId != null && groupsById.has(tab.groupId)) ? groupsById.get(tab.groupId) : null;
      if (group && !seenGroups.has(group.id)) {
        seenGroups.add(group.id);
        var chip = groupChipEls.get(group.id);
        if (!chip) {
          chip = createGroupChipEl(group.id);
          groupChipEls.set(group.id, chip);
        }
        var gColor = group.color || "blue";
        var gName = (group.name && group.name.trim()) ? group.name : MB.t("tabs.groupDefaultName");
        var cnt = memberCounts.get(group.id) || 0;
        chip.dataset.groupColor = gColor;
        chip.classList.toggle("collapsed", !!group.collapsed);
        if (renamingGroupId !== group.id && chip._label.textContent !== gName) {
          chip._label.textContent = gName;
        }
        chip._count.hidden = !group.collapsed;
        if (group.collapsed) chip._count.textContent = String(cnt);
        var gTooltip = group.collapsed ? (gName + " (" + cnt + ")") : gName;
        if (chip.title !== gTooltip) chip.title = gTooltip;
        var expectedChip = prev ? prev.nextSibling : els.tabs.firstChild;
        if (expectedChip !== chip) els.tabs.insertBefore(chip, expectedChip);
        prev = chip;
        layoutParts.push("G:" + group.id + ":" + (group.collapsed ? "1" : "0") + ":" + gName + ":" + cnt);
      }

      seen.add(tab.id);
      var el = tabEls.get(tab.id);
      if (!el) {
        el = createTabEl(tab.id);
        tabEls.set(tab.id, el);
      }
      var title = displayTitle(tab);
      var active = tab.id === state.activeId;
      var inSplit = !!(split && (tab.id === split.primary || tab.id === split.secondary));
      el.classList.toggle("active", active);
      el.classList.toggle("pinned", !!tab.pinned);
      el.classList.toggle("sleeping", tab.state === "sleeping");
      el.classList.toggle("in-group", !!group);
      el.classList.toggle("in-split", inSplit);
      if (group) el.dataset.groupColor = group.color || "blue";
      else delete el.dataset.groupColor;
      el.hidden = !!(group && group.collapsed);
      el.setAttribute("aria-selected", active ? "true" : "false");
      var tooltip = title;
      if (tab.state === "sleeping") tooltip += "\n" + MB.t("chrome.sleepingTab");
      if (el.title !== tooltip) el.title = tooltip;
      if (el._title.textContent !== title) el._title.textContent = title;
      renderIcon(el._icon, tab, tab.loading && tab.state !== "sleeping");
      renderAudio(el._audio, tab);
      layoutParts.push(
        String(tab.id) + ":" + (tab.pinned ? "1" : "0") + ":" + ((tab.audio || tab.muted) ? "1" : "0") + ":" + (el.hidden ? "1" : "0") + ":" + title
      );
      // Keep DOM order in sync without rebuilding.
      var expectedNext = prev ? prev.nextSibling : els.tabs.firstChild;
      if (expectedNext !== el) els.tabs.insertBefore(el, expectedNext);
      prev = el;
    });
    tabEls.forEach(function (el, id) {
      if (!seen.has(id)) {
        el.remove();
        tabEls.delete(id);
      }
    });
    groupChipEls.forEach(function (chip, gid) {
      if (!seenGroups.has(gid)) {
        if (renamingGroupId === gid) renamingGroupId = null;
        chip.remove();
        groupChipEls.delete(gid);
      }
    });
    if (state.activeId !== lastActiveId) {
      lastActiveId = state.activeId;
      var activeEl = tabEls.get(state.activeId);
      if (activeEl && !activeEl.hidden && activeEl.scrollIntoView) {
        activeEl.scrollIntoView({ block: "nearest", inline: "nearest" });
      }
    }
    var layoutKey = layoutParts.join("\x1f");
    if (layoutKey !== lastTabsLayoutKey) {
      lastTabsLayoutKey = layoutKey;
      updateTitleFades();
    }
  }

  // Fade only titles that are actually cut off (batched read -> write to avoid reflows).
  function updateTitleFades() {
    var reads = [];
    tabEls.forEach(function (el) {
      if (el.hidden) return;
      var t = el._title;
      reads.push([t, t.scrollWidth > t.clientWidth + 1]);
    });
    for (var i = 0; i < reads.length; i++) {
      reads[i][0].classList.toggle("overflow", reads[i][1]);
    }
  }

  window.addEventListener("resize", function () {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(function () {
      if (!state) return;
      var w = window.innerWidth;
      if (w !== lastWindowWidth) {
        lastWindowWidth = w;
        lastTabsLayoutKey = "";
        updateTitleFades();
      }
      scheduleTitlebarMetrics();
    }, 80);
  });

  // ------------------------------------------------------------------
  // Layout placement (horizontal vs vertical sidebar) & titlebar metrics
  // ------------------------------------------------------------------

  function isSidebarLayout(layout) {
    return layout === "sidebarLeft" || layout === "sidebarRight";
  }

  function syncLayoutPlacement(layout) {
    var sidebar = isSidebarLayout(layout);
    if (sidebar) {
      if (els.tabs.parentNode !== els.sidebarScroll) els.sidebarScroll.appendChild(els.tabs);
      if (els.newTab.parentNode !== els.sidebarFooter) els.sidebarFooter.appendChild(els.newTab);
      if (els.statusPills.parentNode !== els.toolRow) els.toolRow.insertBefore(els.statusPills, els.tabSearch);
      if (els.windowControls.parentNode !== els.toolRow) els.toolRow.appendChild(els.windowControls);
      els.sidebarToggle.hidden = false;
      els.sidebar.hidden = false;
    } else {
      if (els.tabs.parentNode !== els.tabRow) els.tabRow.insertBefore(els.tabs, els.tabRow.firstChild);
      if (els.newTab.parentNode !== els.tabRow) els.tabRow.insertBefore(els.newTab, els.spacer);
      if (els.statusPills.parentNode !== els.tabRow) els.tabRow.appendChild(els.statusPills);
      if (layout === "compact") {
        if (els.windowControls.parentNode !== els.toolRow) els.toolRow.appendChild(els.windowControls);
      } else if (els.windowControls.parentNode !== els.tabRow) {
        els.tabRow.appendChild(els.windowControls);
      }
      els.sidebarToggle.hidden = true;
      els.sidebar.hidden = true;
    }
  }

  function reportTitlebarMetrics() {
    if (!state) return;
    var a = state.appearance || {};
    var layout = a.layout || "standard";
    var density = a.density || "comfortable";
    var dragHeight = 0;
    if (!state.fullscreen) {
      if (layout === "standard") dragHeight = density === "compact" ? 34 : 40;
      else dragHeight = density === "compact" ? 38 : 44;
    }
    var leftReserved = 0;
    var rightReserved = 0;
    if (dragHeight > 0) {
      var spacer = null;
      if (isSidebarLayout(layout)) {
        var lr = els.toolSpacerLeft.getBoundingClientRect();
        var rr = els.toolSpacerRight.getBoundingClientRect();
        spacer = rr.width >= lr.width ? els.toolSpacerRight : els.toolSpacerLeft;
      } else {
        spacer = els.spacer;
      }
      var sr = spacer ? spacer.getBoundingClientRect() : null;
      if (!sr || sr.width < 12) {
        leftReserved = Math.max(0, Math.ceil(window.innerWidth));
        rightReserved = 0;
      } else {
        leftReserved = Math.max(0, Math.ceil(sr.left));
        rightReserved = Math.max(0, Math.ceil(window.innerWidth - sr.right));
      }
    }
    if (
      lastTitlebarMetrics &&
      lastTitlebarMetrics.dragHeight === dragHeight &&
      lastTitlebarMetrics.leftReserved === leftReserved &&
      lastTitlebarMetrics.rightReserved === rightReserved
    ) {
      return;
    }
    lastTitlebarMetrics = { dragHeight: dragHeight, leftReserved: leftReserved, rightReserved: rightReserved };
    MB.send({
      cmd: "setTitlebarMetrics",
      dragHeight: dragHeight,
      leftReserved: leftReserved,
      rightReserved: rightReserved,
    });
  }

  function scheduleTitlebarMetrics() {
    clearTimeout(metricsTimer);
    metricsTimer = setTimeout(reportTitlebarMetrics, 60);
  }

  function updateMaximizeLabel() {
    var label = MB.t(state && state.maximized ? "chrome.restore" : "chrome.maximize");
    els.winMax.title = label;
    els.winMax.setAttribute("aria-label", label);
  }

  // ------------------------------------------------------------------
  // Toolbar
  // ------------------------------------------------------------------

  function renderToolbar() {
    var a = state.appearance || {};
    var tb = a.toolbarButtons && typeof a.toolbarButtons === "object" ? a.toolbarButtons : {};
    var showBackFwd = tb.backForward !== false;
    var showReload = tb.reload !== false;
    var showHome = tb.home !== undefined ? !!tb.home : !!a.showHomeButton;
    var showTabSearch = tb.tabSearch !== false;
    var showPrivate = tb.privateWindow !== false;
    var showShieldBtn = tb.shield !== false;
    var showStarBtn = tb.star !== false;
    var showDlBtn = tb.downloads !== false;
    var showSleepBtn = tb.sleepIndicator !== undefined ? !!tb.sleepIndicator : !!a.showMemoryIndicator;
    var showEnergyBtn = tb.energyIndicator !== false;
    var showSidePanelBtn = tb.sidePanel === true;

    els.back.hidden = !showBackFwd;
    els.forward.hidden = !showBackFwd;
    els.back.disabled = !state.canGoBack;
    els.forward.disabled = !state.canGoForward;
    els.reload.hidden = !showReload;
    els.reload.classList.toggle("loading", !!state.loading);
    var reloadLabel = MB.t(state.loading ? "chrome.stop" : "chrome.reload");
    els.reload.title = reloadLabel;
    els.reload.setAttribute("aria-label", reloadLabel);
    els.reload.disabled = !!state.newTab;
    els.home.hidden = !showHome;
    els.navGroup.hidden = !showBackFwd && !showReload && !showHome;
    els.tabSearch.hidden = !showTabSearch;
    els.newPrivate.hidden = !showPrivate;
    els.sidePanelBtn.hidden = !showSidePanelBtn;
    els.sidePanelBtn.classList.toggle("active", !!state.sidePanelOpen);
    els.sidePanelBtn.setAttribute("aria-pressed", state.sidePanelOpen ? "true" : "false");

    if (document.activeElement !== els.address) {
      els.address.value = addressText(state.url, false);
    }
    els.security.dataset.state = state.security;
    var secKey = { secure: "chrome.secure", insecure: "chrome.insecure", internal: "chrome.internal", none: "chrome.search" }[state.security];
    els.security.title = MB.t(secKey || "chrome.search");

    // Zoom badge.
    els.zoom.hidden = state.zoom == null;
    if (state.zoom != null) {
      els.zoom.textContent = state.zoom + "%";
      els.zoom.title = MB.t("chrome.zoom", { percent: state.zoom });
    }

    // Blocker shield.
    var sh = state.shield;
    els.shield.hidden = !sh || !showShieldBtn;
    if (sh && showShieldBtn) {
      els.shield.classList.toggle("active", sh.active);
      els.shield.classList.toggle("paused", !sh.active);
      els.shield.classList.toggle("blocking", sh.active && sh.blocked > 0);
      els.shieldCount.textContent = sh.active && sh.blocked > 0 ? String(sh.blocked > 99 ? "99+" : sh.blocked) : "";
      var label = sh.active ? MB.plural("chrome.blocker", sh.blocked) : MB.t("chrome.blockerPaused");
      els.shield.title = label;
      els.shield.setAttribute("aria-label", label);
    }

    // Star.
    els.star.hidden = !state.bookmarkable || !showStarBtn;
    els.star.classList.toggle("on", !!state.bookmarked);
    var starLabel = MB.t(state.bookmarked ? "chrome.editBookmark" : "chrome.bookmarkPage");
    els.star.title = starLabel;
    els.star.setAttribute("aria-label", starLabel);

    // Downloads.
    var dl = state.downloads;
    els.downloads.hidden = !dl.visible || !showDlBtn;
    els.downloads.classList.toggle("active", dl.active > 0);
    els.ring.style.strokeDashoffset = String(RING * (1 - (dl.active > 0 ? (dl.progress == null ? 0.25 : dl.progress) : 0)));
    var dlLabel = dl.active > 0 ? MB.plural("chrome.downloadsActive", dl.active) : MB.t("chrome.downloads");
    els.downloads.title = dlLabel;
    els.downloads.setAttribute("aria-label", dlLabel);

    var showIndicator = showSleepBtn && !!state.memorySaver;
    els.sleep.hidden = !showIndicator;
    els.sleep.classList.toggle("empty", state.sleepingCount === 0);
    els.sleepCount.textContent = String(state.sleepingCount);
    els.sleep.title = MB.plural("chrome.sleepingTabs", state.sleepingCount);

    // Private badge, split view controls & energy saver indicator.
    els.privateBadge.hidden = !state.isPrivate;
    els.splitControls.hidden = !state.split;
    els.energyIndicator.hidden = !(state.energySaverActive && showEnergyBtn);

    // Custom window controls (hidden on macOS native traffic lights).
    els.windowControls.hidden = !state.customWindowControls;

    // Discreet update pill (zero DOM work when null).
    var upd = state.update || null;
    els.updatePill.hidden = !upd;
    if (upd) {
      var ver = upd.version || "";
      if (ver !== lastUpdateVersion) {
        lastUpdateVersion = ver;
        els.updateOpen.textContent = MB.t("chrome.updateAvailable", { version: ver });
        var updTitle = MB.t("chrome.updateTitle", { version: ver });
        els.updateOpen.title = updTitle;
        els.updateOpen.setAttribute("aria-label", updTitle);
      }
    } else {
      lastUpdateVersion = null;
    }
  }

  // The New Tab page shows an empty address bar with the placeholder.
  // When unfocused and showFullUrl is false, display clean host + path for http(s).
  function addressText(url, focused) {
    if (!url) return "";
    if (MB.isInternal(url) && /:\/\/newtab\/?$/.test(url)) return "";
    var showFull = !!(focused || (state && state.appearance && state.appearance.showFullUrl));
    if (showFull) return url;
    if (!/^https?:\/\//i.test(url)) return url;
    var clean = url.replace(/^https?:\/\//i, "").replace(/^www\./i, "");
    if (/^[^/?#]+\/$/.test(clean)) clean = clean.slice(0, -1);
    return clean;
  }

  function renderBookmarksBar() {
    var a = state.appearance || {};
    var mode = a.bookmarksBarMode;
    var show = mode ? (mode === "always" || (mode === "newTab" && !!state.newTab)) : !!a.showBookmarksBar;
    if (state.isPrivate) show = false;
    els.bookmarksBar.hidden = !show;
    if (!show) return;
    var pinnedGroups = Array.isArray(state.pinnedTabGroups) ? state.pinnedTabGroups : [];
    var key = JSON.stringify({ bm: state.bookmarksBar, pg: pinnedGroups });
    if (key === barKey) return;
    barKey = key;
    var bar = els.bookmarksBar;
    bar.textContent = "";
    if (!pinnedGroups.length && !state.bookmarksBar.length) {
      var empty = document.createElement("span");
      empty.className = "bm-empty";
      empty.textContent = MB.t("chrome.bookmarksEmpty");
      bar.appendChild(empty);
      return;
    }
    pinnedGroups.forEach(function (g) {
      var btn = document.createElement("button");
      btn.className = "bm-group-pill";
      btn.type = "button";
      btn.dataset.groupId = String(g.id);
      btn.dataset.groupColor = g.color || "blue";
      var gName = (g.name && g.name.trim()) ? g.name : MB.t("tabs.groupDefaultName");
      btn.title = gName;
      var dot = document.createElement("span");
      dot.className = "tab-group-dot";
      dot.setAttribute("aria-hidden", "true");
      var label = document.createElement("span");
      label.className = "bm-group-name";
      label.textContent = gName;
      btn.appendChild(dot);
      btn.appendChild(label);
      bar.appendChild(btn);
    });
    if (pinnedGroups.length && state.bookmarksBar.length) {
      var sep = document.createElement("span");
      sep.className = "bm-sep";
      sep.setAttribute("aria-hidden", "true");
      bar.appendChild(sep);
    }
    state.bookmarksBar.forEach(function (b) {
      var btn = document.createElement("button");
      btn.className = "bm";
      btn.type = "button";
      btn.title = b.title + "\n" + b.url;
      btn.dataset.url = b.url;
      var icon = document.createElement("span");
      icon.className = "tab-icon";
      renderIcon(icon, b, false);
      var label = document.createElement("span");
      label.textContent = b.title || MB.hostOf(b.url) || b.url;
      btn.appendChild(icon);
      btn.appendChild(label);
      bar.appendChild(btn);
    });
  }

  els.bookmarksBar.addEventListener("click", function (e) {
    var gp = e.target.closest(".bm-group-pill");
    if (gp && state) {
      var gid = Number(gp.dataset.groupId);
      if (Number.isFinite(gid)) {
        var group = null;
        if (Array.isArray(state.groups)) {
          for (var i = 0; i < state.groups.length; i++) {
            if (state.groups[i].id === gid) { group = state.groups[i]; break; }
          }
        }
        var firstTab = null;
        var activeInGroup = false;
        for (var j = 0; j < state.tabs.length; j++) {
          if (state.tabs[j].groupId === gid) {
            if (!firstTab) firstTab = state.tabs[j];
            if (state.tabs[j].id === state.activeId) activeInGroup = true;
          }
        }
        if (group && group.collapsed) {
          MB.send({ cmd: "toggleTabGroup", id: gid });
          if (firstTab) MB.send({ cmd: "activateTab", id: firstTab.id });
        } else if (firstTab && !activeInGroup) {
          MB.send({ cmd: "activateTab", id: firstTab.id });
        } else {
          MB.send({ cmd: "toggleTabGroup", id: gid });
        }
      }
      return;
    }
    var b = e.target.closest(".bm");
    if (b) MB.send({ cmd: "navigate", input: b.dataset.url });
  });
  els.bookmarksBar.addEventListener("auxclick", function (e) {
    var b = e.target.closest(".bm");
    if (b && e.button === 1) {
      e.preventDefault();
      MB.send({ cmd: "newTab", url: b.dataset.url });
    }
  });

  function renderProgress() {
    var fill = els.progress;
    var loading = !!state.loading;
    var sameTab = lastLoading.id === state.activeId;
    if (loading && (!lastLoading.loading || !sameTab)) {
      clearTimeout(progressCleanupTimer);
      progressCleanupTimer = null;
      fill.style.transition = "none";
      fill.style.opacity = "1";
      fill.style.transform = "scaleX(0.04)";
      void fill.offsetWidth; // commit the start position
      fill.style.transition = "transform 6s cubic-bezier(0.08, 0.6, 0.2, 1)";
      fill.style.transform = "scaleX(0.86)";
    } else if (!loading && lastLoading.loading && sameTab) {
      clearTimeout(progressCleanupTimer);
      fill.style.transition = "transform 160ms ease, opacity 260ms ease 140ms";
      fill.style.transform = "scaleX(1)";
      fill.style.opacity = "0";
      progressCleanupTimer = setTimeout(function () {
        progressCleanupTimer = null;
        fill.style.transition = "none";
        fill.style.transform = "scaleX(0)";
      }, 420);
    } else if (!loading && !sameTab) {
      clearTimeout(progressCleanupTimer);
      progressCleanupTimer = null;
      fill.style.transition = "none";
      fill.style.opacity = "0";
      fill.style.transform = "scaleX(0)";
    }
    lastLoading = { id: state.activeId, loading: loading };
  }

  function update(next) {
    var wasNtp = state && !!state.newTab;
    state = next;
    MB.applyAppearance(state.appearance);
    var root = document.documentElement;
    if (state.chromeHeight !== lastChromeH) {
      lastChromeH = state.chromeHeight;
      root.style.setProperty("--chrome-h", state.chromeHeight + "px");
    }
    var a = state.appearance || {};
    var layout = a.layout || "standard";
    if (layout !== lastLayoutMode) {
      lastLayoutMode = layout;
      syncLayoutPlacement(layout);
      lastTabsLayoutKey = "";
    }
    var collapsed = !!a.sidebarCollapsed;
    if (collapsed !== lastSidebarCollapsed) {
      lastSidebarCollapsed = collapsed;
      if (collapsed) root.dataset.sidebarCollapsed = "true";
      else delete root.dataset.sidebarCollapsed;
      lastTabsLayoutKey = "";
    }
    if (!sidebarDrag && typeof state.sidebarWidth === "number" && state.sidebarWidth !== lastSidebarWidth) {
      lastSidebarWidth = state.sidebarWidth;
      root.style.setProperty("--sidebar-w", state.sidebarWidth + "px");
    }
    var macPad = state.macosTrafficLightsPad || 0;
    if (macPad !== lastMacPad) {
      lastMacPad = macPad;
      root.style.setProperty("--mac-pad-left", macPad + "px");
    }
    var fs = !!state.fullscreen;
    if (fs !== lastFullscreen) {
      lastFullscreen = fs;
      if (fs) root.dataset.fullscreen = "";
      else delete root.dataset.fullscreen;
    }
    var isMax = !!state.maximized;
    if (isMax !== lastMaximized) {
      lastMaximized = isMax;
      if (isMax) root.dataset.maximized = "true";
      else delete root.dataset.maximized;
      updateMaximizeLabel();
    }
    var isPriv = !!state.isPrivate;
    if (isPriv !== lastPrivate) {
      lastPrivate = isPriv;
      if (isPriv) root.dataset.private = "true";
      else delete root.dataset.private;
    }
    if (!a.hoverCard || !a.hoverCard.enabled) {
      cancelTabHover(true);
    }
    renderTabs();
    renderToolbar();
    renderBookmarksBar();
    renderProgress();
    scheduleTitlebarMetrics();
    if (window.mbNtp) window.mbNtp.render(state.newTab || null);
    if (!!state.newTab !== wasNtp && document.activeElement === els.address && !state.newTab) {
      els.address.value = addressText(state.url, true);
    }
  }

  // ------------------------------------------------------------------
  // Tab hover preview card
  // ------------------------------------------------------------------

  function cancelTabHover(sendEnd) {
    if (hoverTimer !== null) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    if (sendEnd && hoverOpen) {
      hoverOpen = false;
      hoverTabId = null;
      MB.send({ cmd: "tabHoverEnd" });
    } else if (!sendEnd) {
      hoverOpen = false;
      hoverTabId = null;
    }
  }

  els.tabs.addEventListener("pointerover", function (e) {
    if (drag) return;
    var hc = state && state.appearance && state.appearance.hoverCard;
    if (!hc || !hc.enabled) {
      cancelTabHover(true);
      return;
    }
    var tabEl = e.target.closest && e.target.closest(".tab");
    if (!tabEl) {
      cancelTabHover(true);
      return;
    }
    var id = Number(tabEl.dataset.id);
    if (!Number.isFinite(id)) return;
    if (id === hoverTabId && (hoverOpen || hoverTimer !== null)) return;
    if (hoverTimer !== null) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    var r = tabEl.getBoundingClientRect();
    var layout = state.appearance.layout || "standard";
    var x = r.left;
    var y = r.bottom;
    if (layout === "sidebarLeft") {
      x = r.right + 6;
      y = Math.max(0, r.top - 6);
    } else if (layout === "sidebarRight") {
      x = Math.max(8, r.left - 268);
      y = Math.max(0, r.top - 6);
    }
    hoverTabId = id;
    if (hoverOpen) {
      MB.send({ cmd: "tabHover", id: id, x: x, y: y });
    } else {
      hoverTimer = setTimeout(function () {
        hoverTimer = null;
        if (drag || hoverTabId !== id) return;
        hoverOpen = true;
        MB.send({ cmd: "tabHover", id: id, x: x, y: y });
      }, 250);
    }
  });

  els.tabs.addEventListener("pointerleave", function () { cancelTabHover(true); });
  els.sidebar.addEventListener("pointerleave", function () { cancelTabHover(true); });

  // ------------------------------------------------------------------
  // Tab strip input: activate, close, middle click, menu, drag to reorder
  // ------------------------------------------------------------------

  function tabIdFrom(target) {
    var el = target.closest && target.closest(".tab");
    return el ? Number(el.dataset.id) : null;
  }

  var drag = null;

  els.tabs.addEventListener("mousedown", function (e) {
    cancelTabHover(true);
    if (e.button !== 0 || e.target.closest(".tab-close") || e.target.closest(".tab-audio") || e.target.closest(".tab-group-chip")) return;
    var id = tabIdFrom(e.target);
    if (id === null) return;
    var prevActiveId = state ? state.activeId : null;
    if (id !== prevActiveId) MB.send({ cmd: "activateTab", id: id });
    var el = tabEls.get(id);
    var vertical = !!(state && state.appearance && isSidebarLayout(state.appearance.layout));
    drag = {
      id: id,
      el: el,
      vertical: vertical,
      startX: e.clientX,
      startY: e.clientY,
      moved: false,
      pinned: el.classList.contains("pinned"),
      prevActiveId: prevActiveId,
      splitEdge: null,
    };
  });

  window.addEventListener("mousemove", function (e) {
    if (winDrag) {
      if (Math.abs(e.clientX - winDrag.x) >= 3 || Math.abs(e.clientY - winDrag.y) >= 3) {
        winDrag = null;
        MB.send({ cmd: "windowDrag" });
      }
    }
    if (sidebarDrag) {
      var layout = state && state.appearance ? state.appearance.layout : "sidebarLeft";
      var delta = layout === "sidebarLeft" ? (e.clientX - sidebarDrag.startX) : (sidebarDrag.startX - e.clientX);
      var nextW = Math.max(160, Math.min(360, Math.round(sidebarDrag.startW + delta)));
      sidebarDrag.width = nextW;
      document.documentElement.style.setProperty("--sidebar-w", nextW + "px");
      return;
    }
    if (!drag) return;
    var dist = drag.vertical ? (e.clientY - drag.startY) : (e.clientX - drag.startX);
    if (!drag.moved && Math.abs(dist) < 6) return;
    if (!drag.moved) {
      drag.moved = true;
      drag.el.classList.add("dragging");
      els.tabs.classList.add("reordering");
    }
    drag.el.style.transform = drag.vertical ? "translateY(" + dist + "px)" : "translateX(" + dist + "px)";
    var canSplit = !!(state && state.appearance && state.appearance.allowDragSplit && state.tabs.length >= 2);
    var nearRight = canSplit && e.clientX >= window.innerWidth - 72;
    drag.splitEdge = nearRight ? "right" : null;
    if (els.splitDropCue) els.splitDropCue.hidden = !nearRight;
  });

  window.addEventListener("mouseup", function (e) {
    winDrag = null;
    if (e.button === 3 || e.button === 4) {
      e.preventDefault();
      if (state && !state.customWindowControls) {
        var now = Date.now();
        if (now - lastXButtonAt >= 120) {
          lastXButtonAt = now;
          MB.send({ cmd: e.button === 3 ? "back" : "forward" });
        }
      }
      return;
    }
    if (sidebarDrag) {
      var finalW = sidebarDrag.width;
      sidebarDrag = null;
      els.sidebarResizer.classList.remove("active");
      lastSidebarWidth = finalW;
      MB.send({ cmd: "setSidebarWidth", width: finalW });
      updateTitleFades();
      scheduleTitlebarMetrics();
      return;
    }
    if (!drag) return;
    var d = drag;
    drag = null;
    if (els.splitDropCue) els.splitDropCue.hidden = true;
    if (!d.moved) return;
    d.el.classList.remove("dragging");
    els.tabs.classList.remove("reordering");
    d.el.style.transform = "";
    if (d.splitEdge && state && state.tabs.length >= 2) {
      var partnerId = (d.prevActiveId != null && d.prevActiveId !== d.id) ? d.prevActiveId : null;
      if (partnerId === null) {
        for (var si = 0; si < state.tabs.length; si++) {
          if (state.tabs[si].id !== d.id) {
            partnerId = state.tabs[si].id;
            break;
          }
        }
      }
      if (partnerId !== null) {
        var primary = (d.prevActiveId != null && d.prevActiveId !== d.id) ? partnerId : d.id;
        var secondary = primary === d.id ? partnerId : d.id;
        MB.send({ cmd: "enterSplitView", primary: primary, secondary: secondary, orientation: "horizontal" });
        return;
      }
    }
    // Final index: count tabs whose center sits before the pointer.
    var order = state.tabs.map(function (t) { return t.id; });
    var index = 0;
    state.tabs.forEach(function (t) {
      if (t.id === d.id) return;
      var el = tabEls.get(t.id);
      if (!el || el.hidden) return;
      var r = el.getBoundingClientRect();
      if (d.vertical ? (r.top + r.height / 2 < e.clientY) : (r.left + r.width / 2 < e.clientX)) index++;
    });
    if (order.indexOf(d.id) !== index) MB.send({ cmd: "moveTab", id: d.id, index: index });
  });

  window.addEventListener("blur", function () {
    winDrag = null;
    cancelTabHover(true);
    if (els.splitDropCue) els.splitDropCue.hidden = true;
    if (drag) {
      drag.el.classList.remove("dragging");
      drag.el.style.transform = "";
      els.tabs.classList.remove("reordering");
      drag = null;
    }
  });

  els.tabs.addEventListener("click", function (e) {
    cancelTabHover(true);
    var chip = e.target.closest(".tab-group-chip");
    if (chip) {
      if (chip.classList.contains("renaming") || e.target.tagName === "INPUT") return;
      var gid = Number(chip.dataset.groupId);
      if (Number.isFinite(gid)) MB.send({ cmd: "toggleTabGroup", id: gid });
      return;
    }
    var audio = e.target.closest(".tab-audio");
    if (audio) {
      var aid = tabIdFrom(audio);
      if (aid !== null) MB.send({ cmd: "tabAction", id: aid, action: "toggle-mute" });
      return;
    }
    var close = e.target.closest(".tab-close");
    if (!close) return;
    var id = tabIdFrom(close);
    if (id !== null) MB.send({ cmd: "closeTab", id: id });
  });

  els.tabs.addEventListener("dblclick", function (e) {
    var chip = e.target.closest(".tab-group-chip");
    if (!chip || chip.classList.contains("renaming")) return;
    e.preventDefault();
    e.stopPropagation();
    var gid = Number(chip.dataset.groupId);
    if (Number.isFinite(gid)) startGroupRename(gid);
  });

  // Middle click closes a tab.
  els.tabs.addEventListener("auxclick", function (e) {
    if (e.button !== 1) return;
    var id = tabIdFrom(e.target);
    if (id !== null) {
      e.preventDefault();
      MB.send({ cmd: "closeTab", id: id });
    }
  });

  els.tabs.addEventListener("contextmenu", function (e) {
    cancelTabHover(true);
    var id = tabIdFrom(e.target);
    if (id === null) return;
    e.preventDefault();
    MB.send({ cmd: "tabContextMenu", id: id, x: e.clientX, y: e.clientY });
  });

  // Vertical wheel scrolls the horizontal tab strip horizontally.
  els.tabs.addEventListener("wheel", function (e) {
    if (state && state.appearance && isSidebarLayout(state.appearance.layout)) return;
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      els.tabs.scrollLeft += e.deltaY;
      e.preventDefault();
    }
  }, { passive: false });

  // Frameless titlebar drag & double-click maximize on empty bar / spacer area.
  function isInteractiveTarget(target) {
    return !!(target && target.closest && target.closest(
      "button, a, input, select, textarea, .tab, .tab-group-chip, .pill, #omnibox, #window-controls, #sidebar, #bookmarks-bar"
    ));
  }

  els.bar.addEventListener("mousedown", function (e) {
    if (e.button !== 0 || e.detail !== 1) return;
    if (isInteractiveTarget(e.target)) return;
    winDrag = { x: e.clientX, y: e.clientY };
  });

  els.bar.addEventListener("dblclick", function (e) {
    if (e.button !== 0) return;
    if (isInteractiveTarget(e.target)) return;
    winDrag = null;
    MB.send({ cmd: "windowToggleMaximize" });
  });

  // Sidebar drag-resize handle (sends setSidebarWidth once on mouseup).
  els.sidebarResizer.addEventListener("mousedown", function (e) {
    if (e.button !== 0 || !state || !state.appearance) return;
    if (!isSidebarLayout(state.appearance.layout) || state.appearance.sidebarCollapsed) return;
    e.preventDefault();
    var currentW = state.sidebarWidth || state.appearance.sidebarWidth || 224;
    sidebarDrag = { startX: e.clientX, startW: currentW, width: currentW };
    els.sidebarResizer.classList.add("active");
  });

  els.sidebarToggle.addEventListener("click", function () { MB.send({ cmd: "toggleSidebar" }); });
  els.winMin.addEventListener("click", function () { MB.send({ cmd: "windowMinimize" }); });
  els.winMax.addEventListener("click", function () { MB.send({ cmd: "windowToggleMaximize" }); });
  els.winClose.addEventListener("click", function () { MB.send({ cmd: "windowClose" }); });

  els.newTab.addEventListener("click", function () { MB.send({ cmd: "newTab" }); });
  els.back.addEventListener("click", function () { MB.send({ cmd: "back" }); });
  els.forward.addEventListener("click", function () { MB.send({ cmd: "forward" }); });
  els.reload.addEventListener("click", function () {
    MB.send({ cmd: state && state.loading ? "stop" : "reload" });
  });
  els.home.addEventListener("click", function () { MB.send({ cmd: "home" }); });
  els.newPrivate.addEventListener("click", function () { MB.send({ cmd: "newPrivateWindow" }); });
  els.sidePanelBtn.addEventListener("click", function () { MB.send({ cmd: "toggleSidePanel" }); });
  els.splitSwap.addEventListener("click", function () { MB.send({ cmd: "swapSplitView" }); });
  els.splitClose.addEventListener("click", function () { MB.send({ cmd: "exitSplitView" }); });
  els.settings.addEventListener("click", function () { MB.send({ cmd: "openSettings" }); });
  els.sleep.addEventListener("click", function () { MB.send({ cmd: "sleepInactiveTabs" }); });
  els.zoom.addEventListener("click", function () { MB.send({ cmd: "zoomReset" }); });
  els.updateOpen.addEventListener("click", function () { MB.send({ cmd: "openUpdateRelease" }); });
  els.updateDismiss.addEventListener("click", function () {
    if (state && state.update && state.update.version) {
      MB.send({ cmd: "dismissUpdate", version: state.update.version });
    }
  });

  // Popovers open under their button (right edge, bottom).
  function openPanel(name, el) {
    if (!el || el.hidden) return;
    var r = el.getBoundingClientRect();
    MB.send({ cmd: "openPanel", panel: name, x: r.right, y: r.bottom });
  }
  els.star.addEventListener("click", function () { openPanel("bookmark", els.star); });
  els.shield.addEventListener("click", function () { openPanel("shield", els.shield); });
  els.downloads.addEventListener("click", function () { openPanel("downloads", els.downloads); });
  els.tabSearch.addEventListener("click", function () { openPanel("tabSearch", els.tabSearch); });

  // ------------------------------------------------------------------
  // Address bar + suggestions
  // ------------------------------------------------------------------

  function requestSuggestions() {
    var text = els.address.value;
    typed = text;
    var r = els.omnibox.getBoundingClientRect();
    MB.send({ cmd: "suggest", text: text, x: r.left, y: r.bottom, width: r.width });
  }

  function onAddressInput() {
    clearTimeout(suggestTimer);
    if (!els.address.value.trim()) {
      requestSuggestions();
      return;
    }
    suggestTimer = setTimeout(requestSuggestions, 60);
  }

  function closeSuggestions() {
    clearTimeout(suggestTimer);
    if (suggestions.length) MB.send({ cmd: "closeOverlay" });
    suggestions = [];
    selected = -1;
  }

  function moveSelection(delta) {
    if (!suggestions.length) return false;
    selected = (selected + delta + suggestions.length) % suggestions.length;
    els.address.value = selected <= 0 ? typed : suggestions[selected].url;
    MB.send({ cmd: "suggestSelect", index: selected });
    return true;
  }

  els.omnibox.addEventListener("submit", function (e) {
    e.preventDefault();
    clearTimeout(suggestTimer);
    var input = els.address.value.trim();
    if (selected > 0 && suggestions[selected]) input = suggestions[selected].url;
    suggestions = [];
    selected = -1;
    if (!input) return;
    MB.send({ cmd: "navigate", input: input });
    els.address.blur();
  });

  els.address.addEventListener("input", onAddressInput);

  els.address.addEventListener("focus", function () {
    clearTimeout(blurTimer);
    if (state) els.address.value = addressText(state.url, true);
    // Select everything on focus, like every other browser.
    setTimeout(function () { els.address.select(); }, 0);
  });

  els.address.addEventListener("keydown", function (e) {
    if (e.key === "ArrowDown") {
      if (moveSelection(1)) e.preventDefault();
    } else if (e.key === "ArrowUp") {
      if (moveSelection(-1)) e.preventDefault();
    } else if (e.key === "Escape") {
      e.preventDefault();
      clearTimeout(suggestTimer);
      if (suggestions.length) {
        els.address.value = typed;
        closeSuggestions();
        return;
      }
      els.address.value = state ? addressText(state.url, false) : "";
      els.address.blur();
      MB.send({ cmd: "focusPage" });
    }
  });

  els.address.addEventListener("blur", function () {
    // A click on a suggestion moves focus to the list first; give it time.
    clearTimeout(suggestTimer);
    clearTimeout(blurTimer);
    blurTimer = setTimeout(function () {
      if (document.activeElement !== els.address) {
        closeSuggestions();
        if (state) els.address.value = addressText(state.url, false);
      }
    }, 220);
  });

  // Shortcuts while the top bar has focus.
  window.addEventListener("keydown", function (e) {
    var action = mbResolveShortcut(e, MB.isMac);
    if (!action) return;
    if (action === "escape") {
      // Fields, the New Tab context menu and customize drawer handle their own Escape; elsewhere it closes popovers.
      if (e.target === els.address || e.target.tagName === "INPUT" || e.target.tagName === "TEXTAREA") return;
      var ntpCtx = $("ntp-context-menu");
      if (ntpCtx && !ntpCtx.hidden) return;
      var ntpDrawer = $("ntp-drawer");
      if (ntpDrawer && !ntpDrawer.hidden) return;
      MB.send({ cmd: "shortcut", action: action });
      return;
    }
    if (e.target && e.target.tagName === "TEXTAREA" && !e.ctrlKey && !e.metaKey && !e.altKey) return;
    e.preventDefault();
    e.stopPropagation();
    MB.send({ cmd: "shortcut", action: action });
  }, true);

  // No browser context menu on the bar itself (text fields keep theirs).
  document.addEventListener("contextmenu", function (e) {
    if (e.target.tagName !== "INPUT" && e.target.tagName !== "TEXTAREA") e.preventDefault();
  });

  // ------------------------------------------------------------------
  // Live language switching
  // ------------------------------------------------------------------

  window.mbOnLocaleChange = function () {
    lastUpdateVersion = null;
    barKey = "";
    lastTabsLayoutKey = "";
    updateMaximizeLabel();
    var closeLabel = MB.t("chrome.closeTab");
    tabEls.forEach(function (el) {
      el._close.setAttribute("title", closeLabel);
      el._close.setAttribute("aria-label", closeLabel);
      el._audio.dataset.key = "";
    });
    if (window.mbNtp && window.mbNtp.refreshLocale) window.mbNtp.refreshLocale();
  };

  // ------------------------------------------------------------------
  // API used by Rust
  // ------------------------------------------------------------------

  window.mb = {
    update: update,
    setLocale: function (strings, meta) {
      MB.setLocale(strings, meta);
      if (state) update(state);
    },
    focusAddress: function () {
      if (state) els.address.value = addressText(state.url, true);
      els.address.focus();
      els.address.select();
    },
    blurAddress: function () {
      clearTimeout(suggestTimer);
      suggestions = [];
      selected = -1;
      els.address.blur();
    },
    setSuggestions: function (items) {
      if (document.activeElement !== els.address) return;
      suggestions = Array.isArray(items) ? items : [];
      selected = suggestions.length ? 0 : -1;
    },
    suggestionsClosed: function () {
      suggestions = [];
      selected = -1;
    },
    openPanel: function (name) {
      if (name === "bookmark") openPanel("bookmark", els.star);
      else if (name === "tabSearch") openPanel("tabSearch", els.tabSearch);
    },
  };

  MB.send({ cmd: "ready" });
})();
