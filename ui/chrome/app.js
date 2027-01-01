// Top bar controller. Renders the state pushed by Rust (window.mb.update)
// and turns clicks and keys into IPC commands. No framework, no build step.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  // For the few things that one system draws differently.
  document.documentElement.dataset.os = MB.meta.platform;

  var els = {
    top: $("top"),
    bar: $("bar"),
    tabRow: $("tab-row"),
    toolRow: $("tool-row"),
    railLeft: $("rail-left"),
    railRight: $("rail-right"),
    more: $("more"),
    tabs: $("tabs"),
    newTab: $("new-tab"),
    tabCount: $("tab-count"),
    bookmarksBtn: $("bookmarks-btn"),
    splitBtn: $("split-btn"),
    capture: $("capture"),
    timeMachine: $("time-machine"),
    extensions: $("extensions"),
    addExtension: $("add-extension"),
    sidePanel: $("side-panel"),
    sideIcon: $("side-icon"),
    sideName: $("side-name"),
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
    statsBtn: $("stats-btn"),
    mainMenu: $("main-menu"),
    darkSites: $("dark-sites"),
    omnibox: $("omnibox"),
    address: $("address"),
    security: $("security"),
    zoom: $("zoom"),
    pwKey: $("pw-key"),
    shield: $("shield"),
    shieldCount: $("shield-count"),
    star: $("star"),
    tabSearch: $("tab-search"),
    downloads: $("downloads"),
    ring: document.querySelector("#downloads .ring-fill"),
    bookmarksBar: $("bookmarks-bar"),
    statusPills: $("status-pills"),
    privateBadge: $("private-badge"),
    profileBadge: $("profile-badge"),
    profileName: $("profile-name"),
    splitControls: $("split-controls"),
    splitSwap: $("split-swap"),
    splitClose: $("split-close"),
    splitDropCue: $("split-drop-cue"),
    energyIndicator: $("energy-indicator"),
    newPrivate: $("new-private"),
    updatePill: $("update-pill"),
    updateOpen: $("update-open"),
    updateDismiss: $("update-dismiss"),
    updateNow: $("update-now"),
    updateLater: $("update-later"),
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
    tipLayer: $("tip-layer"),
  };

  // Popovers and the button each one hangs from.
  var PANEL_BUTTONS = {
    passwordAutofill: els.pwKey,
    bookmark: els.star,
    shield: els.shield,
    downloads: els.downloads,
    tabSearch: els.tabSearch,
    timeMachine: els.timeMachine,
    extensions: els.extensions,
  };

  // The system draws tooltips above everything, so while a popover, a menu or the tab card is
  // open the labels of the top bar wait in `data-tip`.
  var tipWatch = null;

  function tipOf(el) {
    return el.title || el.dataset.tip || "";
  }

  // True when the text changed.
  function setTip(el, text) {
    if (tipOf(el) === text) return false;
    delete el.dataset.tip;
    el.title = text;
    return true;
  }

  function setText(el, text) {
    if (el.textContent !== text) el.textContent = text;
  }

  // The engine reads a tooltip when the pointer moves, so one that is showing would keep its old
  // text. A scroll of the empty layer over the button makes it look again. After a click it also
  // brings the tooltip back, which is only wanted here, where the text says what the click did.
  function refreshSleepTip() {
    if (!tipWatch && els.sleep.matches(":hover")) els.tipLayer.scrollTop = els.tipLayer.scrollTop ? 0 : 1;
  }

  function hideTip(el) {
    if (!el.title) return;
    el.dataset.tip = el.title;
    el.removeAttribute("title");
  }

  function quietTips(quiet) {
    if (quiet === !!tipWatch) return;
    if (quiet) {
      document.querySelectorAll("[title]").forEach(hideTip);
      // The bar can change meanwhile.
      tipWatch = new MutationObserver(function (changes) {
        changes.forEach(function (c) {
          if (c.type === "attributes") hideTip(c.target);
          else if (c.addedNodes.length) c.target.querySelectorAll("[title]").forEach(hideTip);
        });
      });
      tipWatch.observe(document.documentElement, { subtree: true, childList: true, attributes: true, attributeFilter: ["title"] });
      return;
    }
    tipWatch.disconnect();
    tipWatch = null;
    document.querySelectorAll("[data-tip]").forEach(function (el) {
      if (!el.title) el.title = el.dataset.tip;
      delete el.dataset.tip;
    });
  }

  var state = null;
  var tabEls = new Map();
  var groupChipEls = new Map();
  var renamingGroupId = null;
  var hoverTimer = null;
  var hoverOpen = false;
  var hoverTabId = null;
  var lastLoading = { id: null, loading: false };
  var lastActiveId = null;
  var newTabShown = null; // the tab whose New Tab page is on screen
  var newTabLeaves = null; // timer: it is on its way out
  var lastActivePanel = null;
  var lastChromeH = null;
  var lastFullscreen = null;
  var splitDrag = false;
  var lastMaximized = null;
  var lastPrivate = null;
  var lastLayoutMode = null;
  var lastSidebarLook = null;
  var lastSidebarWidth = null;
  var lastMacPad = null;
  var lastUpdateVersion = null;
  var lastTitlebarMetrics = null;
  var metricsTimer = null;
  var barKey = "";
  var resizeTimer = null;
  var progressCleanupTimer = null;
  var winDrag = null;
  var sidebarDrag = null;
  var lastXButtonAt = 0;
  // Address bar suggestions (list owned by Rust, highlighted index here).
  var suggestions = [];
  var selected = -1;
  var listAsked = false; // Rust shows the list, or is about to
  var blurTimer = null;
  // The tab the address bar shows, and what was typed there and not opened yet (null: nothing,
  // so the bar shows the tab's address). Rust keeps the drafts of the other tabs.
  var addressTab = null;
  var draft = null;
  // The rest of an address the browser knows, selected after what was typed: { text, url }.
  // `completion` is the answer for the text in the bar, `ghost` the same while the bar shows it.
  var completion = null;
  var ghost = null;
  var mayComplete = false; // the last change was a typed character
  var composing = false; // an accent or an input method is not done with the text
  var typing = false; // a key arrived since the bar last lost the keyboard

  var ICON_INTERNAL_LOGO = '<svg class="internal-logo" aria-hidden="true"><use href="#ship-mark"/></svg>';
  var ICON_FOLDER = '<svg class="icon" viewBox="0 0 16 16"><path d="M2.5 4.8a1 1 0 0 1 1-1h2.7l1.3 1.4h5a1 1 0 0 1 1 1v5.3a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1Z"/></svg>';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';
  var ICON_SOUND = '<svg class="icon" viewBox="0 0 16 16"><path d="M3 6.2h2.2L8.5 3.5v9L5.2 9.8H3Z"/><path d="M10.6 5.6a3.4 3.4 0 0 1 0 4.8M12.3 4a5.6 5.6 0 0 1 0 8"/></svg>';
  var ICON_MUTED = '<svg class="icon" viewBox="0 0 16 16"><path d="M3 6.2h2.2L8.5 3.5v9L5.2 9.8H3Z"/><path d="m10.5 6.3 3.2 3.4m0-3.4-3.2 3.4"/></svg>';
  var RING = 62.9; // circumference of .ring-fill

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
        iconEl.classList.add("has-img");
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
      '<span class="tab-group-label"></span>' +
      '<span class="tab-group-count" hidden></span>';
    el._label = el.children[0];
    el._count = el.children[1];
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
    var hoverCard = state.appearance && state.appearance.hoverCard;
    var hasCard = !!(hoverCard && hoverCard.enabled);
    var prev = null;
    state.tabs.forEach(function (tab, idx) {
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
        chip.setAttribute("aria-expanded", group.collapsed ? "false" : "true");
        if (renamingGroupId !== group.id && chip._label.textContent !== gName) {
          chip._label.textContent = gName;
        }
        chip._count.hidden = !group.collapsed;
        if (group.collapsed) chip._count.textContent = String(cnt);
        var gTooltip = group.collapsed ? (gName + " (" + cnt + ")") : gName;
        setTip(chip, gTooltip);
        var expectedChip = prev ? prev.nextSibling : els.tabs.firstChild;
        if (expectedChip !== chip) els.tabs.insertBefore(chip, expectedChip);
        prev = chip;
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
      var prevTab = idx > 0 ? state.tabs[idx - 1] : null;
      var nextTab = idx + 1 < state.tabs.length ? state.tabs[idx + 1] : null;
      var isGroupFirst = !!(group && (!prevTab || prevTab.groupId !== group.id));
      var isGroupLast = !!(group && (!nextTab || nextTab.groupId !== group.id));
      el.classList.toggle("active", active);
      el.classList.toggle("pinned", !!tab.pinned);
      el.classList.toggle("sleeping", tab.state === "sleeping");
      el.classList.toggle("in-group", !!group);
      el.classList.toggle("group-first", isGroupFirst);
      el.classList.toggle("group-last", isGroupLast);
      el.classList.toggle("in-split", !!tab.paired);
      if (group) el.dataset.groupColor = group.color || "blue";
      else delete el.dataset.groupColor;
      // What is on screen stays in the strip, also when its group is closed.
      el.hidden = !!(group && group.collapsed && !active && !inSplit);
      var ariaSel = active ? "true" : "false";
      if (el.getAttribute("aria-selected") !== ariaSel) el.setAttribute("aria-selected", ariaSel);
      // The preview card says the same and more.
      var tooltip = hasCard ? "" : title;
      if (tooltip && tab.state === "sleeping") tooltip += "\n" + MB.t("chrome.sleepingTab");
      setTip(el, tooltip);
      setText(el._title, title);
      renderIcon(el._icon, tab, tab.loading && tab.state !== "sleeping");
      renderAudio(el._audio, tab);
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
    // What changed while a tab is held changes where the others stand.
    if (drag && drag.moved && drag.lands === "stays" && !drag.outside && !drag.splitEdge) arrange(drag);
  }

  function revealActiveTab() {
    var el = state && tabEls.get(state.activeId);
    if (el && !el.hidden) el.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  window.addEventListener("resize", function () {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(function () {
      revealActiveTab();
      scheduleTitlebarMetrics();
    }, 80);
  });

  // ------------------------------------------------------------------
  // Layout placement (horizontal vs vertical sidebar) & titlebar metrics
  // ------------------------------------------------------------------

  function isSidebarLayout(layout) {
    return layout === "sidebarLeft" || layout === "sidebarRight";
  }

  // The narrow sidebar opens over the page while the pointer rests on it. It is laid out open all the
  // time and only its rail shows, so no icon moves. Rust uncovers the rest from under the page, and the
  // styles do that over the New Tab page (`data-sidebar-rail`, `-open` and `-closing`).
  var RAIL_ENTER = 90; // the pointer only crosses it: nothing opens
  var RAIL_LEAVE = 170;
  var RAIL_CLOSES = { smooth: 150, snappy: 95 }; // as in drawer.rs
  var sidebarOpen = false;
  var sidebarTimer = null;
  var sidebarEnd = null;
  var overSidebar = false;

  function opensOnHover() {
    var a = state && state.appearance;
    return !!a && isSidebarLayout(a.layout) && !!a.sidebarCollapsed && !!a.hoverExpandSidebar && !state.fullscreen;
  }

  function openSidebar(on) {
    clearTimeout(sidebarTimer);
    sidebarTimer = null;
    if (sidebarOpen === on) return;
    sidebarOpen = on;
    clearTimeout(sidebarEnd);
    var root = document.documentElement;
    if (on) {
      delete root.dataset.sidebarClosing;
      root.dataset.sidebarOpen = "";
      // The names have to be drawn before the page lets them be seen.
      requestAnimationFrame(function () {
        requestAnimationFrame(function () { if (sidebarOpen) MB.send({ cmd: "openSidebar", on: true }); });
      });
      return;
    }
    MB.send({ cmd: "openSidebar", on: false });
    root.dataset.sidebarClosing = "";
    delete root.dataset.sidebarOpen;
    var still = root.dataset.energySaver === "true";
    sidebarEnd = setTimeout(function () { delete root.dataset.sidebarClosing; },
      still ? 0 : (RAIL_CLOSES[state.appearance.motion] || 80) + 40);
  }

  function closeSidebarSoon() {
    clearTimeout(sidebarTimer);
    sidebarTimer = setTimeout(function close() {
      if (overSidebar) return;
      // A tab is on its way, or its menu or card is open: the names stay.
      if (drag || tipWatch) sidebarTimer = setTimeout(close, 200);
      else openSidebar(false);
    }, RAIL_LEAVE);
  }

  function paintSidebar() {
    var root = document.documentElement;
    var a = state.appearance || {};
    var rail = opensOnHover();
    var look = rail ? "rail" : a.sidebarCollapsed ? "collapsed" : "";
    if (look !== lastSidebarLook) {
      lastSidebarLook = look;
      if (look === "collapsed") root.dataset.sidebarCollapsed = "true";
      else delete root.dataset.sidebarCollapsed;
      if (rail) root.dataset.sidebarRail = MB.isMac ? "mac" : "";
      else {
        clearTimeout(sidebarEnd);
        ["sidebarRail", "sidebarOpen", "sidebarClosing"].forEach(function (name) { delete root.dataset[name]; });
      }
    }
    if (rail) root.style.setProperty("--drawer-w", a.sidebarWidth + "px");
    if (!sidebarDrag && typeof state.sidebarWidth === "number" && state.sidebarWidth !== lastSidebarWidth) {
      lastSidebarWidth = state.sidebarWidth;
      root.style.setProperty("--sidebar-w", state.sidebarWidth + "px");
    }
  }

  // The part of the sidebar that shows, or will in a moment.
  function sidebarEdges() {
    var r = els.sidebar.getBoundingClientRect();
    if (!opensOnHover() || sidebarOpen) return r;
    return state.appearance.layout === "sidebarLeft"
      ? { left: r.left, right: r.left + state.sidebarWidth }
      : { left: r.right - state.sidebarWidth, right: r.right };
  }

  els.sidebar.addEventListener("pointerenter", function () {
    overSidebar = true;
    clearTimeout(sidebarTimer);
    if (!sidebarOpen && opensOnHover()) sidebarTimer = setTimeout(function () { openSidebar(opensOnHover()); }, RAIL_ENTER);
  });
  els.sidebar.addEventListener("pointerleave", function () {
    overSidebar = false;
    clearTimeout(sidebarTimer);
    if (sidebarOpen) closeSidebarSoon();
  });

  function syncLayoutPlacement(layout) {
    var sidebar = isSidebarLayout(layout);
    if (sidebar) {
      if (els.tabs.parentNode !== els.sidebarScroll) els.sidebarScroll.appendChild(els.tabs);
      if (els.newTab.parentNode !== els.sidebarFooter) els.sidebarFooter.appendChild(els.newTab);
      if (els.statusPills.parentNode !== els.railRight) els.railRight.insertBefore(els.statusPills, els.tabCount);
      if (els.windowControls.parentNode !== els.railRight) els.railRight.appendChild(els.windowControls);
      els.sidebar.hidden = false;
    } else {
      if (els.tabs.parentNode !== els.tabRow) els.tabRow.insertBefore(els.tabs, els.tabRow.firstChild);
      if (els.newTab.parentNode !== els.tabRow) els.tabRow.insertBefore(els.newTab, els.spacer);
      if (els.statusPills.parentNode !== els.tabRow) els.tabRow.appendChild(els.statusPills);
      if (layout === "compact") {
        if (els.windowControls.parentNode !== els.railRight) els.railRight.appendChild(els.windowControls);
      } else if (els.windowControls.parentNode !== els.tabRow) {
        els.tabRow.appendChild(els.windowControls);
      }
      els.sidebar.hidden = true;
    }
  }

  function reportTitlebarMetrics() {
    if (!state) return;
    var a = state.appearance || {};
    var layout = a.layout || "standard";
    // The row with the tabs, as `Appearance::drag_height` in config.rs has it.
    var dragHeight = state.fullscreen ? 0 : (layout === "standard" ? els.tabRow : els.toolRow).offsetHeight;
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
    setTip(els.winMax, label);
    els.winMax.setAttribute("aria-label", label);
  }

  // ------------------------------------------------------------------
  // Toolbar
  // ------------------------------------------------------------------

  // The extensions that the person pinned, before the button of all of them.
  var pinnedExtensions = "";
  function renderExtensions() {
    var ext = state.extensions || {};
    var pinned = ext.pinned || [];
    els.extensions.hidden = !ext.any;
    els.addExtension.hidden = !ext.canAdd;
    els.extensions.classList.toggle("asks", !!ext.asks);
    var label = MB.t(ext.asks ? "chrome.extensionsAsk" : "chrome.extensions");
    if (setTip(els.extensions, label)) els.extensions.setAttribute("aria-label", label);
    // A number on a button changes often: the buttons stay.
    var key = JSON.stringify(pinned, function (name, value) { return name === "badge" ? undefined : value; });
    if (key !== pinnedExtensions) {
      pinnedExtensions = key;
      els.railRight.querySelectorAll(".extension-btn").forEach(function (b) { b.remove(); });
      pinned.forEach(function (e) { els.extensions.before(extensionButton(e)); });
    }
    els.railRight.querySelectorAll(".extension-btn").forEach(function (b) {
      b.classList.toggle("panel-open", b.dataset.id === ext.open);
      var e = pinned.filter(function (p) { return p.id === b.dataset.id; })[0];
      if (e) showBadge(b, e);
    });
  }

  // The head of the side panel: Rust says which extension has it open, or nothing.
  function renderSidePanel() {
    var side = state.side, root = document.documentElement;
    els.sidePanel.hidden = !side;
    if (!side) {
      delete root.dataset.side;
      return;
    }
    root.dataset.side = "";
    root.style.setProperty("--side-size", side.width + "px");
    setText(els.sideName, side.name);
    els.sideIcon.hidden = !side.icon;
    if (side.icon) els.sideIcon.src = side.icon;
  }

  function extensionButton(e) {
    var b = document.createElement("button");
    b.type = "button";
    b.className = "icon-btn extension-btn";
    b.dataset.id = e.id;
    b.setAttribute("aria-label", e.name);
    setTip(b, e.name);
    if (e.icon) {
      var img = new Image();
      img.alt = "";
      img.src = e.icon;
      b.appendChild(img);
    } else {
      b.appendChild(els.extensions.querySelector(".icon").cloneNode(true));
    }
    b.addEventListener("click", function () { MB.send({ cmd: "extension", act: "use", id: e.id }); });
    return b;
  }

  // The number that an extension puts on its button.
  function showBadge(b, e) {
    var badge = b.querySelector(".badge");
    var text = e.badge ? e.badge.text : "";
    if (!text) {
      if (badge) {
        badge.remove();
        b.setAttribute("aria-label", e.name);
      }
      return;
    }
    if (!badge) {
      badge = b.appendChild(document.createElement("span"));
      badge.className = "badge";
    }
    var color = e.badge.color ? "rgb(" + e.badge.color.join(",") + ")" : "";
    if (badge.textContent === text && badge.style.background === color) return;
    badge.textContent = text;
    badge.style.background = color;
    b.setAttribute("aria-label", e.name + " " + text);
  }

  // ------------------------------------------------------------------
  // How many buttons have room. The address bar stays in the middle (the grid of #tool-row), so both
  // sides are as wide as the fuller one. What has no room is in the menu of the last button.
  // ------------------------------------------------------------------

  var MOST_BUTTONS = 10; // on one side
  var LEAST = 196; // pixels of the address bar, as in #tool-row
  // Who goes first when it gets narrow, after the pinned extensions (the last one first).
  var LEAVES = ["stats", "darkSites", "privateWindow", "capture", "bookmarks", "timeMachine", "tabCount", "splitView", "tabSearch", "extensions", "downloads"];
  var LEAVES_LEFT = ["home", "forward"];
  var MORE_BUTTONS = {
    stats: els.statsBtn, darkSites: els.darkSites, privateWindow: els.newPrivate, capture: els.capture, bookmarks: els.bookmarksBtn,
    timeMachine: els.timeMachine, tabCount: els.tabCount, splitView: els.splitBtn, tabSearch: els.tabSearch,
    extensions: els.extensions, downloads: els.downloads, home: els.home, forward: els.forward,
  };

  // `leaves`: what may go, in that order. `stays`: how many buttons never do. `more`: the menu is there already.
  // Returns how many go, for `room` pixels.
  function howManyLeave(leaves, stays, room, slot, more) {
    var gone = 0;
    while (gone < leaves) {
      var shown = stays + leaves - gone + (more || gone ? 1 : 0);
      if (shown <= MOST_BUTTONS && shown * slot <= room) break;
      gone += 1;
    }
    // The menu takes the place of one: alone it would win nothing.
    return gone;
  }

  // The narrowest address bar for a window of this width, before the first button goes.
  function leastBar(width) {
    return Math.max(LEAST, Math.min(420, width * 0.32));
  }

  var barKey = "";
  function fitBar() {
    if (!state || state.app || state.fullscreen) return;
    var pad = 2 * (parseFloat(getComputedStyle(els.toolRow).paddingLeft) || 0);
    var width = (els.toolRow.clientWidth || els.bar.clientWidth) - pad;
    var slot = els.mainMenu.offsetWidth;
    if (width <= 0 || !slot) return;
    var gap = parseFloat(getComputedStyle(els.railRight).columnGap) || 0;
    var compact = state.appearance.layout === "compact";
    var there = function (key) { return !MORE_BUTTONS[key].hidden; };
    var pinned = Array.from(els.railRight.querySelectorAll(".extension-btn")).reverse();
    // A running download has to be seen.
    var right = pinned.concat(LEAVES.filter(function (key) {
      return there(key) && !(key === "downloads" && els.downloads.classList.contains("active"));
    }).map(function (key) { return MORE_BUTTONS[key]; }));
    var left = LEAVES_LEFT.filter(there).map(function (key) { return MORE_BUTTONS[key]; });

    var own = function (list) { return list.filter(function (el) { return !el.hidden; }).length; };
    var leftStays = own([els.sidebarToggle, els.back, els.reload]);
    var rightStays = 1 + (els.downloads.classList.contains("active") && there("downloads") ? 1 : 0);
    // What is there beside the buttons: the state of the tabs, the window's own buttons, the traffic lights.
    var beside = function (el) { return el.parentNode === els.railRight && el.offsetWidth ? el.offsetWidth + gap : 0; };
    var rightOther = beside(els.statusPills) + beside(els.windowControls) + (compact || !isSidebarLayout(state.appearance.layout) ? 0 : 16 + gap);
    var leftOther = parseFloat(getComputedStyle(els.railLeft).paddingLeft) || 0;
    var step = slot + gap;
    var half = (width - leastBar(width)) / 2 - gap;
    var leftRoom = half - leftOther;
    var rightRoom = half - rightOther;
    if (compact) {
      // One row for everything: the tabs keep a quarter of it.
      leftRoom = width < 620 ? leftStays * step : width;
      rightRoom = width * 0.66 - Math.max(200, width * 0.26) - (leftStays + left.length) * step - beside(els.windowControls);
    }
    var goneLeft = howManyLeave(left.length, leftStays, leftRoom, step, false);
    var goneRight = howManyLeave(right.length, rightStays, rightRoom, step, goneLeft > 0);
    // The buttons of the window have to stay. Where they need more than their half, the left side has less.
    if (!compact && !goneLeft && goneRight === right.length) {
      var rest = width - LEAST - 2 * gap - rightOther - (rightStays + 1) * step;
      goneLeft = howManyLeave(left.length, leftStays - 1, Math.min(leftRoom, rest - leftOther) - step, step, true);
    }
    var gone = left.slice(0, goneLeft).concat(right.slice(0, goneRight));
    left.concat(right).forEach(function (el) { el.classList.toggle("in-more", gone.indexOf(el) >= 0); });
    els.more.hidden = !gone.length;

    var leftWidth = leftOther + (leftStays + left.length - goneLeft) * step;
    var rightWidth = rightOther + (rightStays + right.length - goneRight + (gone.length ? 1 : 0)) * step;
    var key = leftWidth + " " + Math.max(leftWidth, rightWidth);
    if (key === barKey) return;
    barKey = key;
    els.toolRow.style.setProperty("--left", leftWidth + "px");
    els.toolRow.style.setProperty("--rail", Math.max(leftWidth, rightWidth) + "px");
  }
  // Most news change no button. The sizes are watched below.
  var lastButtons = "";
  function buttonsChanged() {
    var now = state.appearance.layout + (state.app ? "app" : "") + Array.from(els.railLeft.querySelectorAll(".icon-btn"))
      .concat(Array.from(els.railRight.querySelectorAll(".icon-btn"))).map(function (b) {
        return (b.dataset.id || "") + (b === els.more || b.hidden ? 0 : 1) + (b.classList.contains("active") ? "a" : "");
      }).join();
    return now !== lastButtons && ((lastButtons = now), true);
  }
  // Both answer before the next picture: a button never shows where it has no room.
  var barWatch = new ResizeObserver(fitBar);
  barWatch.observe(els.bar);
  barWatch.observe(els.statusPills);

  function showMore() {
    var all = Array.from(els.railLeft.querySelectorAll(".in-more")).concat(Array.from(els.railRight.querySelectorAll(".in-more")));
    var keyOf = function (el) {
      return Object.keys(MORE_BUTTONS).find(function (key) { return MORE_BUTTONS[key] === el; });
    };
    var r = els.more.getBoundingClientRect();
    MB.send({
      cmd: "toolbarContextMenu",
      more: all.filter(function (el) { return !el.hidden; }).map(function (el) {
        return el.dataset.id ? { extension: el.dataset.id } : { button: keyOf(el), off: el.disabled };
      }),
      x: r.right,
      y: r.bottom,
    });
  }

  function renderToolbar() {
    var a = state.appearance || {};
    var tb = a.toolbarButtons && typeof a.toolbarButtons === "object" ? a.toolbarButtons : {};
    var showBackFwd = tb.backForward !== false;
    var showReload = tb.reload !== false;
    var showHome = tb.home !== undefined ? !!tb.home : !!a.showHomeButton;
    var showTabSearch = tb.tabSearch !== false;
    var showPrivate = tb.privateWindow !== false;
    var showStatsBtn = tb.stats !== false;
    var showShieldBtn = tb.shield !== false;
    var showStarBtn = tb.star !== false;
    var showDlBtn = tb.downloads !== false;
    var showSleepBtn = tb.sleepIndicator !== undefined ? !!tb.sleepIndicator : !!a.showMemoryIndicator;
    var showEnergyBtn = tb.energyIndicator !== false;
    var tabs = state.tabs.length;

    els.back.hidden = !showBackFwd;
    els.forward.hidden = !showBackFwd;
    els.back.disabled = !state.canGoBack;
    els.forward.disabled = !state.canGoForward;
    els.reload.hidden = !showReload;
    els.reload.classList.toggle("loading", !!state.loading);
    var reloadLabel = MB.t(state.loading ? "chrome.stop" : "chrome.reload");
    var reloadTip = state.loading ? reloadLabel : MB.withKeys(reloadLabel, "reload");
    if (setTip(els.reload, reloadTip)) els.reload.setAttribute("aria-label", reloadLabel);
    els.reload.disabled = !!state.newTab;
    els.home.hidden = !showHome;
    els.navGroup.hidden = !showBackFwd && !showReload && !showHome;
    els.tabSearch.hidden = !showTabSearch;
    els.newPrivate.hidden = !showPrivate;
    els.statsBtn.hidden = !showStatsBtn;
    els.darkSites.hidden = !tb.darkSites;
    if (tb.darkSites) {
      var dark = !!state.darkSites;
      els.darkSites.classList.toggle("on", dark);
      els.darkSites.setAttribute("aria-pressed", String(dark));
      var darkLabel = MB.t(dark ? "chrome.darkSitesOn" : "chrome.darkSitesOff");
      if (setTip(els.darkSites, darkLabel)) els.darkSites.setAttribute("aria-label", darkLabel);
    }
    els.sidebarToggle.hidden = !(tb.sidebar || isSidebarLayout(a.layout));
    els.bookmarksBtn.hidden = !tb.bookmarks;
    els.capture.hidden = !tb.capture;
    els.capture.disabled = !!state.newTab;
    els.timeMachine.hidden = !state.timeMachineButton;
    els.timeMachine.classList.toggle("has-snapshots", !!state.hasSnapshots);
    els.splitBtn.hidden = !tb.splitView;
    els.splitBtn.classList.toggle("on", !!state.split);
    els.splitBtn.setAttribute("aria-pressed", String(!!state.split));
    els.splitBtn.disabled = !state.split && splitPartner({ id: state.activeId }) === null;
    setTip(els.splitBtn, els.splitBtn.disabled ? MB.t("chrome.splitNeedsTwo") : MB.withKeys(MB.t("chrome.splitView"), "toggle-split"));
    els.tabCount.hidden = !tb.tabCount;
    if (tb.tabCount) {
      setText(els.tabCount.firstChild, tabs > 99 ? "99+" : String(tabs));
      var countLabel = MB.plural("chrome.tabCount", tabs);
      if (setTip(els.tabCount, countLabel)) els.tabCount.setAttribute("aria-label", countLabel);
    }

    renderSecurity();

    // Zoom badge.
    els.zoom.hidden = state.zoom == null || tb.zoom === false;
    if (state.zoom != null) {
      var zoomText = MB.percent(state.zoom);
      setText(els.zoom, zoomText);
      setTip(els.zoom, MB.t("chrome.zoom", { percent: state.zoom }));
    }

    renderExtensions();
    renderSidePanel();

    // Saved passwords key icon (visible only when site has saved logins).
    els.pwKey.hidden = !state.hasSavedPasswords;

    // Blocker shield.
    var sh = state.shield;
    els.shield.hidden = !sh || !showShieldBtn;
    if (sh && showShieldBtn) {
      els.shield.classList.toggle("paused", !sh.active);
      els.shield.classList.toggle("off", sh.off);
      // A window that the site tried to open by itself counts with the blocker off, too.
      var shCount = sh.blocked > 0 ? String(sh.blocked > 99 ? "99+" : sh.blocked) : "";
      setText(els.shieldCount, shCount);
      var idle = sh.off ? "chrome.blockerOff" : "chrome.blockerPaused";
      var label = sh.active || shCount ? MB.plural("chrome.blocker", sh.blocked) : MB.t(idle);
      if (setTip(els.shield, label)) els.shield.setAttribute("aria-label", label);
    }

    // Star (always visible unless hidden by toolbar customization; subtle/disabled on non-bookmarkable pages).
    els.star.hidden = !showStarBtn;
    var canBookmark = !!state.bookmarkable;
    els.star.disabled = !canBookmark;
    els.star.classList.toggle("on", canBookmark && !!state.bookmarked);
    var starLabel = MB.t(canBookmark && state.bookmarked ? "chrome.editBookmark" : "chrome.bookmarkPage");
    if (setTip(els.star, MB.withKeys(starLabel, "bookmark-page"))) els.star.setAttribute("aria-label", starLabel);

    // Downloads.
    var dl = state.downloads || { visible: false, active: 0, progress: null };
    els.downloads.hidden = !(showDlBtn || dl.active > 0);
    els.downloads.classList.toggle("active", dl.active > 0);
    if (lastActivePanel !== (state.activePanel || null)) {
      lastActivePanel = state.activePanel || null;
      for (var panel in PANEL_BUTTONS) {
        var panelBtn = PANEL_BUTTONS[panel];
        panelBtn.classList.toggle("panel-open", panel === lastActivePanel);
      }
      els.mainMenu.classList.toggle("panel-open", lastActivePanel === "menu");
    }
    var ringOffset = String(RING * (1 - (dl.active > 0 ? (dl.progress == null ? 0.25 : dl.progress) : 0)));
    if (els.ring.style.strokeDashoffset !== ringOffset) {
      els.ring.style.strokeDashoffset = ringOffset;
    }
    var dlLabel = dl.active > 0 ? MB.plural("chrome.downloadsActive", dl.active) : MB.t("chrome.downloads");
    if (setTip(els.downloads, MB.withKeys(dlLabel, "open-downloads"))) els.downloads.setAttribute("aria-label", dlLabel);

    var showIndicator = showSleepBtn && !!state.memorySaver;
    els.sleep.hidden = !showIndicator;
    els.sleep.classList.toggle("empty", state.sleepingCount === 0);
    var sleepText = String(state.sleepingCount);
    setText(els.sleepCount, sleepText);
    if (setTip(els.sleep, MB.plural("chrome.sleepingTabs", state.sleepingCount))) refreshSleepTip();

    // Private badge, split view controls & energy saver indicator.
    els.privateBadge.hidden = !state.isPrivate;
    // Which profile it is, in words. With only one there is nothing to say.
    els.profileBadge.hidden = !state.profile;
    if (state.profile) {
      setText(els.profileName, state.profile);
      setTip(els.profileBadge, MB.t("chrome.profileTitle", { name: state.profile }));
      els.profileBadge.disabled = !!state.isPrivate;
    }
    els.splitControls.hidden = !state.split;
    els.energyIndicator.hidden = !(state.energySaverActive && showEnergyBtn);

    // Custom window controls (hidden on macOS native traffic lights).
    els.windowControls.hidden = !state.customWindowControls;

    // Discreet update pill (zero DOM work when null).
    var upd = state.update || null;
    els.updatePill.hidden = !upd;
    showUpdateNotice(upd && upd.ready ? upd : null);
    if (upd && !upd.ready) {
      var ver = upd.version || "";
      if (ver !== lastUpdateVersion) {
        lastUpdateVersion = ver;
        els.updateOpen.textContent = MB.t("chrome.updateAvailable", { version: upd.displayVersion });
        var updTitle = MB.t("chrome.updateTitle", { version: upd.displayVersion });
        els.updateOpen.title = updTitle;
        els.updateOpen.setAttribute("aria-label", updTitle);
      }
    } else {
      lastUpdateVersion = null;
    }
  }

  // What the connection is, or that the text is searched for: a lock says nothing about a text that
  // is still being typed.
  var SECURITY_TIPS = { secure: "chrome.secure", insecure: "chrome.insecure", internal: "chrome.internal", none: "chrome.search" };
  function renderSecurity() {
    var now = state.newTab || draft !== null ? "none" : state.security;
    if (els.security.dataset.state !== now) els.security.dataset.state = now;
    els.security.hidden = now === "none" && !!state.appearance && state.appearance.showEngineIcon === false;
    setTip(els.security, MB.t(SECURITY_TIPS[now] || "chrome.search"));
  }

  // An automatic update is ready: the pill offers to restart, and counts down when Rust does.
  var updateCount = null;
  function showUpdateNotice(upd) {
    clearInterval(updateCount);
    updateCount = null;
    els.updatePill.classList.toggle("ready", !!upd);
    els.updateNow.hidden = els.updateLater.hidden = !upd;
    els.updateDismiss.hidden = !!upd;
    if (!upd) return;
    var left = upd.seconds;
    function show() {
      els.updateOpen.textContent = left
        ? MB.t("chrome.updateRestartsIn", { version: upd.displayVersion, seconds: left })
        : MB.t("chrome.updateReady", { version: upd.displayVersion });
    }
    els.updateOpen.title = MB.t("chrome.updateTitle", { version: upd.displayVersion });
    show();
    if (!left) return;
    updateCount = setInterval(function () {
      left -= 1;
      if (left > 0) show();
      else clearInterval(updateCount);
    }, 1000);
  }

  // The New Tab page shows an empty address bar with the placeholder.
  // When unfocused and showFullUrl is false, display clean host + path for http(s).
  function addressText(url, focused) {
    if (!url || url === "about:blank") return "";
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
    var show = mode ? (mode === "always" || (mode === "newTab" && (!!state.newTab || newTabStays()))) : !!a.showBookmarksBar;
    els.bookmarksBar.hidden = !show;
    if (!show) return;
    var pinnedGroups = Array.isArray(state.pinnedTabGroups) ? state.pinnedTabGroups : [];
    var key = JSON.stringify([state.bookmarksBar, state.bookmarksMore, pinnedGroups, a.uiFont, a.uiScale]);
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
      if (b.folder != null) {
        btn.dataset.folder = String(b.folder);
        btn.title = b.title;
        btn.setAttribute("aria-haspopup", "menu");
        btn.innerHTML = ICON_FOLDER;
      } else {
        var icon = document.createElement("span");
        icon.className = "tab-icon";
        btn.dataset.url = b.url;
        btn.title = b.title ? b.title + "\n" + b.url : b.url;
        btn.draggable = true;
        renderIcon(icon, b, false);
        btn.appendChild(icon);
      }
      // A bookmark without a name shows its picture only.
      if (b.title) {
        var label = document.createElement("span");
        label.className = "bm-name";
        label.textContent = b.title;
        btn.appendChild(label);
      } else btn.setAttribute("aria-label", MB.hostOf(b.url) || b.url);
      bar.appendChild(btn);
    });
    bar.appendChild(moreBookmarks);
    fitBookmarks();
  }

  var moreBookmarks = document.createElement("button");
  moreBookmarks.className = "bm bm-more";
  moreBookmarks.type = "button";
  moreBookmarks.setAttribute("aria-haspopup", "menu");
  moreBookmarks.innerHTML = '<svg class="icon" viewBox="0 0 16 16"><path d="m4 4.5 3.5 3.5L4 11.5m4.5-7L12 8l-3.5 3.5"/></svg>';

  // What has no room on the bar is in the menu of its last button.
  function fitBookmarks() {
    var bar = els.bookmarksBar;
    if (moreBookmarks.parentNode !== bar || !bar.clientWidth) return;
    var all = Array.from(bar.querySelectorAll(".bm")).filter(function (b) { return b !== moreBookmarks; });
    all.concat(moreBookmarks).forEach(function (b) { b.hidden = false; });
    var ends = all.map(function (b) { return b.offsetLeft + b.offsetWidth; });
    var room = bar.clientWidth - parseFloat(getComputedStyle(bar).paddingRight);
    var fits = function () { return ends.filter(function (end) { return end <= room; }).length; };
    var shown = fits();
    if (shown === all.length && !state.bookmarksMore) {
      moreBookmarks.hidden = true;
      return;
    }
    room -= moreBookmarks.offsetWidth + 2;
    shown = fits();
    all.forEach(function (b, i) { b.hidden = i >= shown; });
    moreBookmarks.dataset.from = String(shown);
    moreBookmarks.title = MB.t("chrome.moreBookmarks");
    moreBookmarks.setAttribute("aria-label", moreBookmarks.title);
  }
  new ResizeObserver(fitBookmarks).observe(els.bookmarksBar);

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
        } else if (!firstTab) {
          MB.send({ cmd: "newTabInGroup", groupId: gid });
        } else {
          MB.send({ cmd: "toggleTabGroup", id: gid });
        }
      }
      return;
    }
    var b = e.target.closest(".bm");
    if (b && b.dataset.url) MB.openLink(e, b.dataset.url);
    else if (b) openBookmarkMenu(e);
  });
  els.bookmarksBar.addEventListener("auxclick", function (e) {
    var b = e.target.closest(".bm");
    if (b && b.dataset.url && e.button === 1) MB.openLink(e, b.dataset.url);
  });
  function openBookmarkMenu(e) {
    var b = e.target.closest(".bm");
    if (!b) {
      // The bar itself: only what can be done with it, not what it shows already.
      if (e.type !== "contextmenu" || e.target.closest(".bm-group-pill")) return;
      e.preventDefault();
      MB.send({ cmd: "bookmarksMenu", from: 1e6, x: e.clientX, y: e.clientY });
      return;
    }
    e.preventDefault();
    var r = b.getBoundingClientRect();
    if (b.dataset.url) {
      MB.send({ cmd: "toolbarContextMenu", bookmark: b.dataset.url, x: r.left, y: r.bottom });
      return;
    }
    var folder = b.dataset.folder ? Number(b.dataset.folder) : null;
    MB.send({ cmd: "bookmarksMenu", folder: folder, from: Number(b.dataset.from || 0), x: r.left, y: r.bottom });
  }
  MB.dragRows(els.bookmarksBar, ".bm:not(.bm-more)", true, function (row, target, after) {
    if (target.dataset.folder) {
      MB.send({ cmd: "moveBookmarkToFolder", url: row.dataset.url, folderId: Number(target.dataset.folder) });
    } else MB.send({ cmd: "placeBookmark", url: row.dataset.url, nextTo: target.dataset.url, after: after });
  });
  els.bookmarksBar.addEventListener("contextmenu", openBookmarkMenu);
  // WebKit on Linux sends no "contextmenu" for these keys.
  els.bookmarksBar.addEventListener("keydown", function (e) {
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) openBookmarkMenu(e);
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

  // The New Tab page covers the next one until that is drawn. The bookmarks bar over it stays as long,
  // or everything on it would jump up first.
  function newTabStays() {
    return !state.newTab && (newTabShown !== null || newTabLeaves !== null);
  }

  function renderHeight() {
    if (state.chromeHeight === lastChromeH || newTabStays()) return;
    lastChromeH = state.chromeHeight;
    document.documentElement.style.setProperty("--chrome-h", state.chromeHeight + "px");
  }

  function update(next) {
    state = next;
    MB.applyAppearance(state.appearance);
    var root = document.documentElement;
    renderHeight();
    var a = state.appearance || {};
    var layout = a.layout || "standard";
    if (layout !== lastLayoutMode) {
      lastLayoutMode = layout;
      syncLayoutPlacement(layout);
    }
    if (sidebarOpen && !opensOnHover()) openSidebar(false);
    paintSidebar();
    var macPad = state.macosTrafficLightsPad || 0;
    if (macPad !== lastMacPad) {
      lastMacPad = macPad;
      root.style.setProperty("--mac-pad-left", macPad + "px");
    }
    if (state.split) root.dataset.split = state.split.orientation;
    else delete root.dataset.split;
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
    if (state.app) renderApp(state.app);
    var tabChanged = state.activeId !== addressTab;
    // The page changes at once, and so does the bar.
    if (tabChanged) root.dataset.switching = "";
    syncAddress();
    renderTabs();
    renderToolbar();
    if (buttonsChanged()) fitBar();
    renderBookmarksBar();
    renderProgress();
    // Last, so the strip already has its final width.
    if (state.activeId !== lastActiveId) {
      lastActiveId = state.activeId;
      revealActiveTab();
    }
    scheduleTitlebarMetrics();
    if (window.mbNtp) {
      if (state.newTab) {
        window.mbNtp.render(state.newTab, state.activeId, state.searchDraft);
        // Back where the person was writing.
        if (tabChanged && state.searchDraft && draft === null) window.mbNtp.focusSearch();
      } else if (newTabShown !== null) {
        // This view gets small once the next page is drawn.
        clearTimeout(newTabLeaves);
        newTabLeaves = setTimeout(leaveNewTab, 300);
      }
    }
    if (tabChanged) {
      void els.top.offsetHeight; // applies the new colours before the transitions return
      delete root.dataset.switching;
    }
    var shown = state.newTab ? state.activeId : null;
    if (shown !== null && shown !== newTabShown) reportNewTab(shown);
    newTabShown = shown;
  }

  // The window of an installed site says its name, and the address of a page that isn't of the site.
  // A page could write anything into its title, so that isn't shown.
  var appTitle = null;
  function renderApp(app) {
    if (!appTitle) {
      document.documentElement.dataset.app = "";
      appTitle = document.createElement("div");
      appTitle.id = "app-title";
      appTitle.append(document.createElement("span"), document.createElement("span"));
      els.spacer.replaceChildren(appTitle);
    }
    setText(appTitle.firstChild, app.name);
    setText(appTitle.lastChild, app.address || "");
    appTitle.lastChild.classList.toggle("insecure", state.security === "insecure");
  }

  function leaveNewTab() {
    clearTimeout(newTabLeaves);
    newTabLeaves = null;
    if (state.newTab) return;
    window.mbNtp.render(null, state.activeId);
    renderHeight();
    renderBookmarksBar();
    scheduleTitlebarMetrics();
  }

  window.addEventListener("resize", function () {
    if (newTabLeaves !== null) leaveNewTab();
  });

  // The previous page stays on screen until this one covers the window and is drawn.
  function reportNewTab(id) {
    if (state.activeId !== id) return;
    if (window.innerHeight <= els.top.offsetHeight) {
      window.addEventListener("resize", function () { reportNewTab(id); }, { once: true });
      return;
    }
    requestAnimationFrame(function () {
      requestAnimationFrame(function () { MB.send({ cmd: "newTabShown", id: id }); });
    });
  }

  // ------------------------------------------------------------------
  // Tab hover preview card
  // ------------------------------------------------------------------

  // The first card waits for the pointer to rest. The next ones come at once, also over the small gap
  // between two tabs.
  var HOVER_CARD_WIDTH = 280; // as in overlay.rs
  var HOVER_DELAY = 300;
  var HOVER_STAYS_WARM = 400;
  var hoverClosedAt = -Infinity;

  function cancelTabHover(sendEnd) {
    if (hoverTimer !== null) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    if (sendEnd && hoverOpen) {
      hoverClosedAt = performance.now();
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
    hoverTabId = id;
    if (hoverOpen || performance.now() - hoverClosedAt < HOVER_STAYS_WARM) showTabCard(tabEl);
    else {
      hoverTimer = setTimeout(function () {
        hoverTimer = null;
        if (!drag && hoverTabId === id && tabEl.isConnected) showTabCard(tabEl);
      }, HOVER_DELAY);
    }
  });

  // Under the tab, or beside the whole sidebar, which can be open over the page by now.
  function showTabCard(tabEl) {
    var r = tabEl.getBoundingClientRect();
    var x = r.left;
    var y = r.bottom;
    if (isSidebarLayout(state.appearance.layout)) {
      var bar = sidebarEdges();
      x = state.appearance.layout === "sidebarLeft" ? bar.right : Math.max(8, bar.left - HOVER_CARD_WIDTH);
      y = Math.max(0, r.top - 6);
    }
    hoverOpen = true;
    MB.send({ cmd: "tabHover", id: Number(tabEl.dataset.id), x: x, y: y });
  }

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
  // A tab of another window that is over this one.
  var visitor = null;
  var dropLineEl = null;
  // How far from the strip the pointer has to be, in pixels, until the tab leaves it.
  var LEAVES_AT = 48;

  function ensureDropLine() {
    if (!dropLineEl) {
      dropLineEl = document.createElement("div");
      dropLineEl.id = "tab-drop-line";
      dropLineEl.className = "tab-drop-line";
      dropLineEl.setAttribute("aria-hidden", "true");
      dropLineEl.hidden = true;
    }
    if (dropLineEl.parentNode !== els.tabs) els.tabs.appendChild(dropLineEl);
    return dropLineEl;
  }

  // Also puts the tabs that moved aside back where they belong.
  function clearDragIndicators() {
    tabEls.forEach(function (el) { el.style.transform = ""; });
    groupChipEls.forEach(function (chip) {
      chip.classList.remove("drop-target");
      chip.style.transform = "";
    });
    if (dropLineEl) {
      dropLineEl.hidden = true;
      delete dropLineEl.dataset.groupColor;
    }
  }

  function groupColorOf(gid) {
    if (gid == null) return "";
    var chip = groupChipEls.get(gid);
    if (chip && chip.dataset.groupColor) return chip.dataset.groupColor;
    if (state && Array.isArray(state.groups)) {
      for (var i = 0; i < state.groups.length; i++) {
        if (state.groups[i].id === gid) return state.groups[i].color || "blue";
      }
    }
    return "";
  }

  function updateDragDropTarget(d, clientX, clientY) {
    if (!state || !Array.isArray(state.tabs)) return { index: 0, dropChipGroupId: null, dropGroupId: null };

    var pointer = d.vertical ? clientY : clientX;
    var hitChipId = null;

    // 1. For unpinned tabs, hit-test every visible tab-group chip (±6px along main axis).
    if (!d.pinned) {
      groupChipEls.forEach(function (chip, gid) {
        if (hitChipId !== null || chip.hidden || !chip.isConnected) return;
        var r = chip.getBoundingClientRect();
        if (r.width === 0 && r.height === 0) return;
        var hit = d.vertical
          ? (clientY >= r.top - 6 && clientY <= r.bottom + 6 && clientX >= r.left - 10 && clientX <= r.right + 10)
          : (clientX >= r.left - 6 && clientX <= r.right + 6 && clientY >= r.top - 10 && clientY <= r.bottom + 10);
        if (hit) hitChipId = gid;
      });
    }

    if (hitChipId !== null) {
      groupChipEls.forEach(function (chip, gid) {
        chip.classList.toggle("drop-target", gid === hitChipId);
      });
      if (dropLineEl) dropLineEl.hidden = true;
      d.dropChipGroupId = hitChipId;
      d.dropGroupId = hitChipId;
      return { index: null, dropChipGroupId: hitChipId, dropGroupId: hitChipId };
    }

    groupChipEls.forEach(function (chip) {
      chip.classList.remove("drop-target");
    });

    // 2. Compute insertion index among tabs and collect visible peers for slot & group detection.
    var targetIndex = 0;
    var visiblePeers = [];
    var lastPinnedItem = null;
    for (var i = 0; i < state.tabs.length; i++) {
      var t = state.tabs[i];
      if (t.id === d.id) continue;
      var tPinned = !!t.pinned;
      if (!d.pinned && tPinned) {
        targetIndex++;
        var pel = tabEls.get(t.id);
        if (pel && !pel.hidden) {
          var pr = pel.getBoundingClientRect();
          lastPinnedItem = {
            tab: t,
            start: d.vertical ? pr.top : pr.left,
            end: d.vertical ? pr.bottom : pr.right,
          };
        }
        continue;
      }
      if (d.pinned && !tPinned) continue;

      var el = tabEls.get(t.id);
      if (el && !el.hidden) {
        var r = el.getBoundingClientRect();
        var start = d.vertical ? r.top : r.left;
        var end = d.vertical ? r.bottom : r.right;
        var center = (start + end) / 2;
        if (center < pointer) targetIndex++;
        visiblePeers.push({ tab: t, start: start, end: end, center: center });
      } else if (t.groupId != null) {
        var cChip = groupChipEls.get(t.groupId);
        if (cChip && !cChip.hidden) {
          var cr = cChip.getBoundingClientRect();
          var cCenter = d.vertical ? (cr.top + cr.height / 2) : (cr.left + cr.width / 2);
          if (cCenter < pointer) targetIndex++;
        }
      }
    }

    // Determine adjacent visible tabs around the insertion slot.
    var slotPos = 0;
    while (slotPos < visiblePeers.length && visiblePeers[slotPos].center < pointer) {
      slotPos++;
    }
    var beforeItem = slotPos > 0 ? visiblePeers[slotPos - 1] : null;
    var afterItem = slotPos < visiblePeers.length ? visiblePeers[slotPos] : null;

    var dropGroupId = null;
    var beforeG = (!d.pinned && beforeItem && beforeItem.tab.groupId != null) ? beforeItem.tab.groupId : null;
    var afterG = (!d.pinned && afterItem && afterItem.tab.groupId != null) ? afterItem.tab.groupId : null;
    var afterChipRect = null;
    if (afterG !== null) {
      var afterChip = groupChipEls.get(afterG);
      if (afterChip && !afterChip.hidden) afterChipRect = afterChip.getBoundingClientRect();
    }

    if (!d.pinned) {
      if (beforeG !== null && beforeG === afterG) {
        dropGroupId = beforeG;
      } else {
        if (afterG !== null) {
          var afterChipEnd = afterChipRect ? (d.vertical ? afterChipRect.bottom : afterChipRect.right) : -Infinity;
          if (pointer >= afterChipEnd && pointer >= afterItem.start - 2) {
            dropGroupId = afterG;
          }
        }
        if (dropGroupId === null && beforeG !== null) {
          var trailingMargin = afterItem ? 2 : 12;
          if (pointer <= beforeItem.end + trailingMargin) {
            dropGroupId = beforeG;
          }
        }
      }
    }

    // Position the crisp 2px drop-indicator line inside #tabs.
    var lineCoord = null;
    if (afterItem) {
      if (dropGroupId === null && afterG !== null && beforeG !== afterG && afterChipRect) {
        lineCoord = (d.vertical ? afterChipRect.top : afterChipRect.left) - 2;
      } else if (beforeItem && beforeG === afterG) {
        // In the middle of the gap between the two.
        lineCoord = (beforeItem.end + afterItem.start) / 2 - 1;
      } else {
        lineCoord = afterItem.start - 1;
      }
    } else if (beforeItem) {
      lineCoord = beforeItem.end + 1;
    } else if (lastPinnedItem) {
      lineCoord = lastPinnedItem.end + 1;
    }

    var line = ensureDropLine();
    if (lineCoord !== null) {
      var tabsRect = els.tabs.getBoundingClientRect();
      if (d.vertical) {
        // Behind the last tab the list ends: the line stays inside of it.
        var localY = Math.max(0, Math.round(Math.min(lineCoord - tabsRect.top, els.tabs.clientHeight - 2) + els.tabs.scrollTop));
        line.style.top = localY + "px";
        line.style.left = "";
      } else {
        var localX = Math.max(0, Math.round(Math.min(lineCoord - tabsRect.left, els.tabs.clientWidth - 2) + els.tabs.scrollLeft));
        line.style.left = localX + "px";
        line.style.top = "";
      }
      var gColor = groupColorOf(dropGroupId);
      if (gColor) line.dataset.groupColor = gColor;
      else delete line.dataset.groupColor;
      line.hidden = false;
    } else {
      line.hidden = true;
    }

    d.dropChipGroupId = null;
    d.dropGroupId = dropGroupId;
    d.targetIndex = targetIndex;
    return { index: targetIndex, dropChipGroupId: null, dropGroupId: dropGroupId };
  }

  // The tabs and group names that the strip shows, as `MBReorder` takes them. They are where the
  // layout has them: what one has moved aside doesn't count.
  function stripItems(vertical) {
    var known = new Map();
    state.tabs.forEach(function (t) {
      var el = tabEls.get(t.id);
      var group = t.groupId != null ? t.groupId : null;
      if (el) known.set(el, { id: t.id, pinned: !!t.pinned, chip: null, group: group, collapsed: false });
    });
    (state.groups || []).forEach(function (g) {
      var chip = groupChipEls.get(g.id);
      if (chip) known.set(chip, { id: null, pinned: false, chip: g.id, group: null, collapsed: !!g.collapsed });
    });
    var items = [];
    Array.prototype.forEach.call(els.tabs.children, function (el) {
      var item = known.get(el);
      if (!item || el.hidden) return;
      item.el = el;
      item.start = vertical ? el.offsetTop : el.offsetLeft;
      item.size = vertical ? el.offsetHeight : el.offsetWidth;
      item.crossStart = vertical ? el.offsetLeft : el.offsetTop;
      item.crossSize = vertical ? el.offsetWidth : el.offsetHeight;
      items.push(item);
    });
    return items;
  }

  // A point of the window in the strip, along it and across it, however far it has scrolled.
  function inStrip(vertical, x, y) {
    var r = els.tabs.getBoundingClientRect();
    var across = x - r.left + els.tabs.scrollLeft;
    var down = y - r.top + els.tabs.scrollTop;
    return vertical ? { along: down, across: across } : { along: across, across: down };
  }

  // Whether that is the dragged tab, or a part of the dragged group.
  function isHeld(d, item) {
    return d.group === null ? item.id === d.id : item.chip === d.group || item.group === d.group;
  }

  function othersOf(d) {
    return d.items.filter(function (item) { return !isHeld(d, item); });
  }

  // The dragged tab or group under the pointer, and the others out of the way of where it would land.
  function arrange(d) {
    var items = stripItems(d.vertical);
    var held = items.filter(isHeld.bind(null, d));
    if (!held.length) return null;
    var now = inStrip(d.vertical, d.x, d.y);
    var own = held[0], ownLast = held[held.length - 1], last = items[items.length - 1];
    var delta = Math.max(items[0].start - own.start,
      Math.min(now.along - d.grabAt, last.start + last.size - ownLast.start - ownLast.size));
    var found = d.group !== null ? MBReorder.placeGroup(items, d.group, delta)
      : MBReorder.place(items, items.indexOf(own), delta, now.along, now.across);
    items.forEach(function (item, i) {
      var by = Math.round(held.indexOf(item) >= 0 ? delta : found.shifts[i]);
      item.el.style.transform = by ? (d.vertical ? "translateY(" : "translateX(") + by + "px)" : "";
      if (item.chip !== null) item.el.classList.toggle("drop-target", item.chip === found.onChip);
    });
    d.items = items;
    return found;
  }

  // Which place among the other tabs that is. Those of a closed group stand where its name does.
  function indexOfSlot(d, slot) {
    var places = new Map();
    othersOf(d).forEach(function (item, i) {
      places.set(item.chip !== null ? "g" + item.chip : "t" + item.id, i);
    });
    return state.tabs.filter(function (t) {
      var at = places.has("t" + t.id) ? places.get("t" + t.id) : places.get("g" + t.groupId);
      return t.id !== d.id && at !== undefined && at < slot;
    }).length;
  }

  // While a tab is held near an end of a strip that has more, the strip scrolls. A step for each
  // frame, and no more frames once it can't go on or the pointer leaves.
  var SCROLL_ZONE = 32;

  function scrollSpeed(d) {
    if (d.lands !== "stays" || d.outside || d.splitEdge) return 0;
    var r = (d.vertical ? els.sidebarScroll : els.tabs).getBoundingClientRect();
    var at = d.vertical ? d.y : d.x;
    var start = d.vertical ? r.top : r.left, end = d.vertical ? r.bottom : r.right;
    var deep = at < start + SCROLL_ZONE ? at - start - SCROLL_ZONE : Math.max(0, at - end + SCROLL_ZONE);
    return Math.round(Math.max(-SCROLL_ZONE, Math.min(SCROLL_ZONE, deep)) / 2);
  }

  function scrollAtEdge(d) {
    if (d.frame || !scrollSpeed(d)) return;
    d.frame = requestAnimationFrame(function () {
      d.frame = 0;
      if (drag !== d) return;
      var box = d.vertical ? els.sidebarScroll : els.tabs;
      var side = d.vertical ? "scrollTop" : "scrollLeft";
      var before = box[side];
      box[side] = before + scrollSpeed(d);
      if (box[side] === before) return;
      arrange(d);
      scrollAtEdge(d);
    });
  }

  // Whether the pointer is over the right edge of the page, where a tab goes into Split View.
  function atSplitEdge(d, x, y) {
    if (!state || !state.appearance || !state.appearance.allowDragSplit) return false;
    // The strip itself is no part of the page: a tab is put in order up to its end.
    var strip = (d.vertical ? els.sidebar : els.tabs).getBoundingClientRect();
    if (x >= strip.left && x <= strip.right && y >= strip.top && y <= strip.bottom) return false;
    var inside = x >= window.innerWidth - 72 && x <= window.innerWidth && y >= 0 && y <= window.innerHeight;
    return inside && splitPartner(d) !== null;
  }

  // Whether the pointer is clear of the strip: of its row, or of the sidebar.
  function isOutside(d, x, y) {
    if (atSplitEdge(d, x, y)) return false;
    var r = (d.vertical ? els.sidebar : els.tabs).getBoundingClientRect();
    var beside = d.vertical ? Math.max(r.left - x, x - r.right) : Math.max(-x, x - window.innerWidth);
    var over = d.vertical ? Math.max(-y, y - window.innerHeight) : Math.max(r.top - y, y - r.bottom);
    return Math.max(beside, over) > LEAVES_AT;
  }

  // Private tabs never leave their window, and neither does a whole group.
  function staysInWindow(d) {
    return d.group !== null || !!(state && state.isPrivate);
  }

  // Tell the window about the drag (only it sees the other windows).
  function tellDrag(d, step) {
    if (state && !staysInWindow(d)) {
      MB.send({ cmd: "tabDrag", id: d.id, step: step, outside: d.outside, x: d.grabX, y: d.grabY });
    }
  }

  // How the dragged tab looks: it follows the pointer in the strip, and stays pale in its place while it
  // would go to another window.
  function showLanding(d, lands) {
    d.lands = lands;
    d.els.forEach(function (el) { el.classList.toggle("leaving", lands !== "stays"); });
    document.documentElement.classList.toggle("tab-goes", lands === "own" || lands === "into");
    document.documentElement.classList.toggle("tab-refused", lands === "refused");
    if (lands !== "stays") {
      d.el.style.transform = "";
      d.splitEdge = null;
      els.splitDropCue.hidden = true;
      clearDragIndicators();
    }
  }

  function endDrag() {
    var d = drag;
    drag = null;
    els.splitDropCue.hidden = true;
    // First, so that nothing slides back.
    els.tabs.classList.remove("reordering");
    clearDragIndicators();
    if (!d) return;
    if (d.frame) cancelAnimationFrame(d.frame);
    showLanding(d, "stays");
    d.els.forEach(function (el) { el.classList.remove(d.look); });
    d.el.style.transform = "";
    if (d.moved) {
      els.tabs.blur();
      els.tabs.removeAttribute("tabindex");
      MB.send({ cmd: "focusPage" });
    }
  }

  function cancelDrag() {
    if (!drag) return;
    if (drag.moved) tellDrag(drag, "cancel");
    endDrag();
  }

  // Where a tab of another window goes in this strip: nearest to the pointer, wherever over the window it is.
  function tabOver(x, y, pinned, drop) {
    if (x === null || !state) {
      visitor = null;
      if (!drag) clearDragIndicators();
      return;
    }
    if (!visitor) visitor = { id: -1, vertical: isSidebarLayout(state.appearance.layout) };
    visitor.pinned = pinned;
    var r = els.tabs.getBoundingClientRect();
    var place = updateDragDropTarget(visitor, x, Math.min(Math.max(y, r.top + 1), r.bottom - 1));
    if (!drop) return;
    visitor = null;
    clearDragIndicators();
    var index = place.index;
    var group = place.dropGroupId;
    if (index === null) {
      // On the name of a group: at its end.
      index = 0;
      state.tabs.forEach(function (t, i) { if (t.groupId === group) index = i + 1; });
    }
    MB.send({ cmd: "tabDropHere", index: index, groupId: pinned ? null : group });
  }

  document.addEventListener("keydown", function (e) {
    if (e.key !== "Escape" || !drag || !drag.moved) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    cancelDrag();
  }, true);

  // A click on the tab that is already open takes its page to the top, and back (Rust decides).
  // It waits for the time of a double click, which means something else.
  var againTimer = 0;
  // The button that lets a group go also clicks on its name, which would fold it.
  var groupWasDragged = false;
  els.tabs.addEventListener("mousedown", function (e) {
    groupWasDragged = false;
    cancelTabHover(true);
    // In a list that scrolls, Chromium begins to scroll with the pointer here and never sends the click.
    if (e.button === 1) e.preventDefault();
    clearTimeout(againTimer);
    if (e.button !== 0 || e.target.closest(".tab-close") || e.target.closest(".tab-audio")) return;
    var chip = e.target.closest(".tab-group-chip");
    if (chip) return holdGroup(chip, e);
    var id = tabIdFrom(e.target);
    if (id === null) return;
    var prevActiveId = state ? state.activeId : null;
    if (id !== prevActiveId) MB.send({ cmd: "activateTab", id: id });
    var el = tabEls.get(id);
    var vertical = !!(state && state.appearance && isSidebarLayout(state.appearance.layout));
    var box = el.getBoundingClientRect();
    var strip = els.tabs.getBoundingClientRect();
    drag = {
      id: id,
      group: null,
      el: el,
      els: [el],
      look: "dragging",
      vertical: vertical,
      startX: e.clientX,
      startY: e.clientY,
      moved: false,
      pinned: el.classList.contains("pinned"),
      prevActiveId: prevActiveId,
      splitEdge: null,
      dropChipGroupId: null,
      dropGroupId: null,
      targetIndex: null,
      outside: false,
      // Where the pointer is, and where in the strip it took the tab.
      x: e.clientX,
      y: e.clientY,
      grabAt: inStrip(vertical, e.clientX, e.clientY).along,
      items: [],
      frame: 0,
      lands: "stays",
      // The first tab of a window has the corner of this strip.
      grabX: vertical ? e.clientX : strip.left + Math.min(e.clientX - box.left, 180),
      grabY: vertical ? strip.top + e.clientY - box.top : e.clientY,
    };
  });

  // The name of a group and its tabs, as they are now.
  function partsOfGroup(group) {
    var tabs = state.tabs.filter(function (t) { return t.groupId === group && tabEls.has(t.id); });
    return [groupChipEls.get(group)].concat(tabs.map(function (t) { return tabEls.get(t.id); }));
  }

  // A group is dragged by its name.
  function holdGroup(chip, e) {
    var group = Number(chip.dataset.groupId);
    if (!state || !Number.isFinite(group) || renamingGroupId === group) return;
    var vertical = !!(state.appearance && isSidebarLayout(state.appearance.layout));
    drag = {
      id: null,
      group: group,
      el: chip,
      els: partsOfGroup(group),
      look: "group-moving",
      vertical: vertical,
      startX: e.clientX,
      startY: e.clientY,
      moved: false,
      splitEdge: null,
      outside: false,
      x: e.clientX,
      y: e.clientY,
      grabAt: inStrip(vertical, e.clientX, e.clientY).along,
      items: [],
      frame: 0,
      lands: "stays",
    };
  }

  // The tab to put beside this one: the one that was active when it is dragged, or else the first. The New Tab
  // page can't be half of the window, as this page draws it in the whole of it.
  function splitPartner(d) {
    var fits = state ? state.tabs.filter(function (t) { return addressText(t.url, true) !== ""; }) : [];
    if (!fits.some(function (t) { return t.id === d.id; })) return null;
    var others = fits.filter(function (t) { return t.id !== d.id; });
    if (others.some(function (t) { return t.id === d.prevActiveId; })) return d.prevActiveId;
    return others.length ? others[0].id : null;
  }

  // Bar between two split tabs. With a sidebar this page lies behind the whole window, and the
  // bar is the only part of it left uncovered. In the other layouts the window handles the drag.
  function splitRatioAt(e) {
    var gap = 6;
    if (state.split.orientation === "vertical") {
      var top = els.top.getBoundingClientRect().height;
      return (e.clientY - top - gap / 2) / (window.innerHeight - top - gap);
    }
    var side = els.sidebar.getBoundingClientRect().width;
    var left = state.appearance.layout === "sidebarLeft" ? side : 0;
    return (e.clientX - left - gap / 2) / (window.innerWidth - side - gap);
  }

  document.addEventListener("mousedown", function (e) {
    var empty = e.target === document.body || e.target === document.documentElement;
    if (e.button !== 0 || !empty || !state || !state.split) return;
    e.preventDefault();
    splitDrag = true;
  });

  window.addEventListener("mousemove", function (e) {
    if (splitDrag) {
      MB.send({ cmd: "setSplitRatio", ratio: splitRatioAt(e) });
      return;
    }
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
    // The button was let go where nobody told this page.
    if (!(e.buttons & 1) || !drag.el.isConnected) return cancelDrag();
    drag.x = e.clientX;
    drag.y = e.clientY;
    drag.outside = isOutside(drag, e.clientX, e.clientY);
    // In any direction: nobody draws a level line.
    var gone = Math.max(Math.abs(e.clientX - drag.startX), Math.abs(e.clientY - drag.startY));
    if (!drag.moved && gone < 5 && !drag.outside) return;
    if (!drag.moved) {
      drag.moved = true;
      groupWasDragged = drag.group !== null;
      drag.els.forEach(function (el) { el.classList.add(drag.look); });
      els.tabs.classList.add("reordering");
      // For Escape: the page has the keyboard since the tab was clicked.
      els.tabs.tabIndex = -1;
      els.tabs.focus({ preventScroll: true });
      MB.send({ cmd: "focusStrip" });
    }
    tellDrag(drag, "move");
    if (staysInWindow(drag)) showLanding(drag, drag.outside ? "refused" : "stays");
    if (drag.lands !== "stays") return;
    if (drag.outside) {
      // The only tab of its window, over that window: nothing would happen.
      return clearDragIndicators();
    }
    var nearRight = atSplitEdge(drag, e.clientX, e.clientY);
    drag.splitEdge = nearRight ? "right" : null;
    els.splitDropCue.hidden = !nearRight;
    if (nearRight) {
      clearDragIndicators();
      var by = (drag.vertical ? e.clientY - drag.startY : e.clientX - drag.startX) + "px)";
      drag.el.style.transform = (drag.vertical ? "translateY(" : "translateX(") + by;
    } else {
      arrange(drag);
      scrollAtEdge(drag);
    }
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
    if (splitDrag) {
      splitDrag = false;
      return;
    }
    if (sidebarDrag) {
      var finalW = sidebarDrag.width;
      sidebarDrag = null;
      els.sidebarResizer.classList.remove("active");
      lastSidebarWidth = finalW;
      MB.send({ cmd: "setSidebarWidth", width: finalW });
      scheduleTitlebarMetrics();
      return;
    }
    if (!drag) return;
    var d = drag;
    if (!d.moved) {
      endDrag();
      if (d.group === null && d.prevActiveId === d.id && e.detail === 1) {
        againTimer = setTimeout(function () {
          if (state && state.activeId === d.id) MB.send({ cmd: "activateTab", id: d.id, again: true });
        }, 300);
      }
      return;
    }
    d.outside = isOutside(d, e.clientX, e.clientY);
    var leaves = d.outside || d.lands !== "stays";
    tellDrag(d, leaves ? "drop" : "cancel");
    d.x = e.clientX;
    d.y = e.clientY;
    var drop = leaves || d.splitEdge || !state || !Array.isArray(state.tabs) ? null : arrange(d);
    var move = drop && moveOf(d, drop);
    // The strip shows the new order at once, not the old one until the window answers.
    if (move && drop.onChip === null) {
      var next = othersOf(d)[drop.slot];
      // A tab of the group may have closed while it was dragged.
      var parts = d.group !== null ? partsOfGroup(d.group) : d.els;
      parts.forEach(function (el) { els.tabs.insertBefore(el, next ? next.el : null); });
    }
    endDrag();
    if (move) return MB.send(move);
    if (leaves || !d.splitEdge) return;
    var partnerId = splitPartner(d);
    var first = partnerId === d.prevActiveId;
    MB.send({
      cmd: "enterSplitView",
      primary: first ? partnerId : d.id,
      secondary: first ? d.id : partnerId,
      orientation: "horizontal",
    });
  });

  // What letting go there changes, if anything.
  function moveOf(d, drop) {
    if (d.group !== null) {
      return drop.stays ? null : { cmd: "moveTabGroup", id: d.group, index: indexOfSlot(d, drop.slot) };
    }
    var order = state.tabs.map(function (t) { return t.id; });
    var dragged = state.tabs[order.indexOf(d.id)];
    if (!dragged) return null;
    var group = dragged.groupId != null ? dragged.groupId : null;
    if (!d.pinned && drop.onChip !== null) {
      return drop.onChip === group ? null : { cmd: "moveTabToGroup", id: d.id, groupId: drop.onChip, index: null };
    }
    var index = indexOfSlot(d, drop.slot);
    if (!d.pinned && drop.group !== group) return { cmd: "moveTabToGroup", id: d.id, groupId: drop.group, index: index };
    return order.indexOf(d.id) !== index ? { cmd: "moveTab", id: d.id, index: index } : null;
  }

  window.addEventListener("blur", function () {
    winDrag = null;
    cancelTabHover(true);
    // The page of the tab gets the keyboard while the button is still down: the next move of the pointer
    // says whether it is.
    if (!drag || !drag.moved) clearDragIndicators();
  });

  els.tabs.addEventListener("click", function (e) {
    cancelTabHover(true);
    var chip = e.target.closest(".tab-group-chip");
    if (chip) {
      if (groupWasDragged || chip.classList.contains("renaming") || e.target.tagName === "INPUT") return;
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

  var DOUBLE_CLICKS = { close: "close", pin: "toggle-pin", duplicate: "duplicate", sleep: "sleep" };

  els.tabs.addEventListener("dblclick", function (e) {
    var chip = e.target.closest(".tab-group-chip");
    if (!chip) {
      var id = tabIdFrom(e.target);
      var action = state && DOUBLE_CLICKS[state.doubleClick];
      // Two quick clicks on a button, such as the ×, are meant for the button.
      if (id !== null && action && !e.target.closest("button")) MB.send({ cmd: "tabAction", id: id, action: action });
      return;
    }
    if (chip.classList.contains("renaming")) return;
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
    var chip = e.target.closest && e.target.closest(".tab-group-chip");
    if (chip) {
      e.preventDefault();
      e.stopPropagation();
      var gid = Number(chip.dataset.groupId);
      if (Number.isFinite(gid)) {
        MB.send({ cmd: "tabGroupContextMenu", groupId: gid, x: e.clientX, y: e.clientY });
      }
      return;
    }
    var id = tabIdFrom(e.target);
    if (id === null) return;
    e.preventDefault();
    MB.send({ cmd: "tabContextMenu", id: id, x: e.clientX, y: e.clientY });
  });

  // The wheel over the tabs scrolls a strip that is too long or, when the person chose so, goes to
  // the next tab. A sleeping tab waits until the wheel rests on it: no page on the way is loaded
  // only to be left again.
  var wheelSum = 0;
  var wheelTab = null;
  var wheelTimer = null;

  function markWheelTab(id) {
    var old = tabEls.get(wheelTab);
    if (old) old.classList.remove("next");
    wheelTab = id;
    var el = tabEls.get(id);
    if (!el) return;
    el.classList.add("next");
    el.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  function goToWheelTab() {
    var id = wheelTab;
    if (state && id !== state.activeId && tabEls.has(id)) MB.send({ cmd: "activateTab", id: id });
    // Until Rust has answered, the next notch counts from here.
    wheelTimer = setTimeout(function () { markWheelTab(null); }, 300);
  }

  function wheelStep(by) {
    var shown = state.tabs.filter(function (t) { return !tabEls.get(t.id).hidden; });
    var from = tabEls.has(wheelTab) ? wheelTab : state.activeId;
    var next = shown[shown.findIndex(function (t) { return t.id === from; }) + by];
    if (!next) return;
    clearTimeout(wheelTimer);
    markWheelTab(next.id);
    wheelTimer = setTimeout(goToWheelTab, next.state === "sleeping" ? 160 : 0);
  }

  els.tabs.addEventListener("wheel", function (e) {
    if (!state || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
    if (state.wheelSwitches) {
      e.preventDefault();
      // 120 is a notch of a wheel, down being negative. The small steps of a touchpad add up to it.
      var moved = -(e.wheelDeltaY || -e.deltaY);
      wheelSum = wheelSum * moved < 0 ? moved : wheelSum + moved;
      if (Math.abs(wheelSum) < 120) return;
      wheelStep(wheelSum > 0 ? 1 : -1);
      wheelSum = 0;
      return;
    }
    if (state.appearance && isSidebarLayout(state.appearance.layout)) return;
    els.tabs.scrollLeft += e.deltaY;
    e.preventDefault();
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
  els.splitSwap.addEventListener("click", function () { MB.send({ cmd: "swapSplitView" }); });
  els.splitClose.addEventListener("click", function () { MB.send({ cmd: "exitSplitView" }); });
  els.bookmarksBtn.addEventListener("click", function () { MB.send({ cmd: "openPage", page: "bookmarks" }); });
  els.splitBtn.addEventListener("click", function () { MB.send({ cmd: "shortcut", action: "toggle-split" }); });
  els.capture.addEventListener("click", function () { MB.send({ cmd: "capturePage" }); });
  els.tabCount.addEventListener("click", function () { openPanel("tabSearch", els.tabCount); });
  els.statsBtn.addEventListener("click", function () { MB.send({ cmd: "openPage", page: "stats" }); });
  els.darkSites.addEventListener("click", function () { MB.send({ cmd: "toggleDarkSites" }); });
  els.sleep.addEventListener("click", function () { MB.send({ cmd: "sleepInactiveTabs" }); });
  els.zoom.addEventListener("click", function () { MB.send({ cmd: "zoomReset" }); });
  els.updateOpen.addEventListener("click", function () { MB.send({ cmd: "showUpdate" }); });
  els.updateNow.addEventListener("click", function () { MB.send({ cmd: "restartForUpdate" }); });
  els.updateLater.addEventListener("click", function () { MB.send({ cmd: "updateLater" }); });
  els.updateDismiss.addEventListener("click", function () {
    if (state && state.update && state.update.version) {
      MB.send({ cmd: "dismissUpdate", version: state.update.version });
    }
  });

  // Popovers open under their button (right edge, bottom).

  function openPanel(name, el) {
    if (!el || el.hidden || el.disabled) return;
    clearTimeout(blurTimer);
    suggestions = [];
    selected = -1;
    var r = el.getBoundingClientRect();
    // A narrow window can drop the button; its shortcut still opens the panel.
    if (r.width === 0) r = (els.more.hidden ? els.mainMenu : els.more).getBoundingClientRect();
    MB.send({ cmd: "openPanel", panel: name, x: r.right, y: r.bottom });
  }
  // The view that shows the panels exists only while it is used, and a new one takes a moment.
  // A pointer that rests on a button is about to click: the moment passes meanwhile.
  var PREPARE_AFTER = 40;
  function prepareOverlay() {
    if (!lastActivePanel) MB.send({ cmd: "prepareOverlay" });
  }
  function prepareOnHover(el) {
    var timer = 0;
    el.addEventListener("mouseenter", function () { timer = setTimeout(prepareOverlay, PREPARE_AFTER); });
    el.addEventListener("mouseleave", function () { clearTimeout(timer); });
  }
  function bindPopoverButton(btn, panelName) {
    prepareOnHover(btn);
    btn.addEventListener("mousedown", function (e) {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
    });
    btn.addEventListener("click", function (e) {
      e.stopPropagation();
      openPanel(panelName, btn);
    });
  }
  prepareOnHover(els.more);
  els.more.addEventListener("click", showMore);

  // The main menu, under its button. `keyboard`: asked for with a key. `onButton`: with the keyboard on it.
  function openMenu(keyboard, onButton) {
    var r = els.mainMenu.getBoundingClientRect();
    // Full screen has no toolbar, and so no menu.
    if (!r.width) return;
    clearTimeout(blurTimer);
    suggestions = [];
    selected = -1;
    MB.send({ cmd: "mainMenu", x: r.right, y: r.bottom, keyboard: keyboard, button: onButton });
  }
  prepareOnHover(els.mainMenu);
  els.mainMenu.addEventListener("mousedown", function (e) {
    if (e.button === 0) e.preventDefault();
  });
  els.mainMenu.addEventListener("click", function (e) {
    e.stopPropagation();
    // A click that a key made has no count.
    openMenu(e.detail === 0, e.detail === 0);
  });
  els.addExtension.addEventListener("click", MB.single(function () { MB.send({ cmd: "extension", act: "get" }); }));
  $("side-close").addEventListener("click", function () { MB.send({ cmd: "extension", act: "closeSide" }); });
  for (var panelName in PANEL_BUTTONS) bindPopoverButton(PANEL_BUTTONS[panelName], panelName);

  // ------------------------------------------------------------------
  // Address bar + suggestions
  // ------------------------------------------------------------------

  // Nobody searches history for this much text: the list just closes.
  var SUGGEST_LIMIT = 512;

  // The bar keeps its focused element while a page or another window has the keyboard.
  function hasKeyboard() {
    return document.activeElement === els.address && (typing || document.hasFocus());
  }

  // Sent with every change, so nothing is lost when the tab closes right after the last key.
  function setDraft(text) {
    if (text === "" && !addressText(state && state.url, true)) text = null;
    if (text === null && draft === null) return;
    draft = text;
    if (state) renderSecurity();
    if (addressTab !== null) MB.sendDraft(addressTab, "omnibox", text);
  }

  // The bar shows the draft of the active tab, or its address: never anything of another tab.
  function syncAddress() {
    if (!state) return;
    if (state.activeId !== addressTab) {
      addressTab = state.activeId;
      suggestions = [];
      selected = -1;
      completion = ghost = null;
      draft = typeof state.omniboxDraft === "string" ? state.omniboxDraft : null;
      // The page of the tab gets the keyboard, but the news arrives a few frames later.
      if (!state.newTab) els.address.blur();
    } else if (selected > 0 || (ghost && hasKeyboard())) {
      return; // the arrow keys show a suggestion, or the bar a completed address
    }
    var text = draft !== null ? draft : addressText(state.url, hasKeyboard());
    if (els.address.value === text) return;
    els.address.value = text;
    if (!hasKeyboard()) return;
    if (draft === null) els.address.select();
    else els.address.setSelectionRange(text.length, text.length);
  }

  function requestSuggestions() {
    var text = els.address.value;
    if (text.length > SUGGEST_LIMIT) text = "";
    if (!text.trim() && !listAsked) return; // nothing to close
    listAsked = !!text.trim();
    var r = els.omnibox.getBoundingClientRect();
    MB.send({ cmd: "suggest", text: text, x: r.left, y: r.bottom, width: r.width, inline: mayComplete });
  }

  // Letters are compared without case, except in the path of an address.
  function continues(full, typed) {
    var start = full.slice(0, typed.length);
    return full.length > typed.length &&
      (start === typed || (start.toLowerCase() === typed.toLowerCase() && !/[^:/]\//.test(typed)));
  }

  // Show the completed address, its new part selected: the next key replaces it.
  function showGhost() {
    var typed = draft || "";
    ghost = null;
    if (!completion || !mayComplete || composing || !continues(completion.text, typed)) return;
    if (els.address.value !== typed || els.address.selectionStart !== typed.length) return;
    ghost = { text: typed + completion.text.slice(typed.length), url: completion.url };
    els.address.value = ghost.text;
    els.address.setSelectionRange(typed.length, ghost.text.length);
  }

  // Back to exactly what was typed.
  function showTyped() {
    ghost = null;
    els.address.value = draft || "";
    if (hasKeyboard()) els.address.setSelectionRange(els.address.value.length, els.address.value.length);
  }

  function dropGhost() {
    if (ghost) showTyped();
  }

  // The completed address becomes what was typed.
  function acceptGhost() {
    if (!ghost) return false;
    ghost = completion = null;
    mayComplete = false;
    setDraft(els.address.value);
    return true;
  }

  function onAddressInput(e) {
    // Only typing is completed: not what Backspace, Delete, Undo or a paste leaves.
    typing = true;
    mayComplete = !composing && state.appearance.inlineCompletion !== false &&
      (!e || /^insert(Text|CompositionText|FromComposition)$/.test(e.inputType));
    ghost = null;
    setDraft(els.address.value);
    // The answer for "gi" also continues "git": no flicker until the next one is here.
    if (completion && !continues(completion.text, els.address.value)) completion = null;
    showGhost();
    requestSuggestions();
  }

  function closeSuggestions() {
    // Asking for nothing closes the list, also one that is still on its way.
    if (listAsked) MB.send({ cmd: "suggest", text: "", x: 0, y: 0, width: 0, inline: false });
    listAsked = false;
    suggestions = [];
    selected = -1;
    completion = null;
    dropGhost();
  }

  function moveSelection(delta) {
    if (!suggestions.length) return false;
    selected = (selected + delta + suggestions.length) % suggestions.length;
    ghost = null;
    if (selected > 0) {
      els.address.value = suggestions[selected].url;
    } else {
      showTyped();
      showGhost();
    }
    MB.send({ cmd: "suggestSelect", index: selected });
    return true;
  }

  els.omnibox.addEventListener("submit", function (e) {
    e.preventDefault();
    var input = els.address.value.trim();
    if (selected > 0 && suggestions[selected]) input = suggestions[selected].url;
    else if (ghost) input = ghost.url;
    suggestions = [];
    selected = -1;
    completion = ghost = null;
    if (!input) return;
    setDraft(null);
    MB.send({ cmd: "navigate", input: input });
    els.address.blur();
  });

  els.address.addEventListener("input", onAddressInput);

  els.address.addEventListener("compositionstart", function () { composing = true; });
  els.address.addEventListener("compositionend", function () {
    composing = false;
    // Engines disagree on whether the last `input` comes before or after this.
    if (els.address.value) onAddressInput(null);
  });

  // A click puts the caret in the completed address: from there on it is text like any other.
  els.address.addEventListener("mousedown", function () {
    acceptGhost();
    prepareOverlay(); // the list of suggestions comes with the first letter
  });

  // A cursor that blinks draws the bar again for as long as nobody types. It rests after 5 seconds,
  // as the system's own does, and stays in sight.
  var caretTimer = 0;
  function blinkAgain() {
    clearTimeout(caretTimer);
    document.body.classList.remove("caret-rests");
    caretTimer = setTimeout(function () {
      document.body.classList.add("caret-rests");
    }, 5000);
  }
  ["focusin", "keydown", "input", "pointerdown"].forEach(function (type) {
    document.addEventListener(type, blinkAgain, true);
  });
  // WebKit doesn't know how to let it rest: there it doesn't blink while it is in the bar. Stopped later it
  // could be out of sight just then, and nothing brings it back but a letter.
  if (!CSS.supports("caret-animation", "manual")) {
    window.addEventListener("focus", function () { MB.send({ cmd: "caretRests", on: true }); });
    window.addEventListener("blur", function () { MB.send({ cmd: "caretRests", on: false }); });
    if (document.hasFocus()) MB.send({ cmd: "caretRests", on: true });
  }

  els.address.addEventListener("focus", function () {
    // WebKitGTK goes on to the next field when this page gets the keyboard for a dragged tab.
    if (drag && drag.moved) return els.tabs.focus({ preventScroll: true });
    clearTimeout(blurTimer);
    if (draft !== null) return;
    if (state) els.address.value = addressText(state.url, true);
    // Select everything on focus, like every other browser.
    setTimeout(function () { if (draft === null) els.address.select(); }, 0);
  });

  els.address.addEventListener("keydown", function (e) {
    if (e.key === "ArrowDown") {
      if (moveSelection(1)) e.preventDefault();
    } else if (e.key === "ArrowUp") {
      if (moveSelection(-1)) e.preventDefault();
    } else if (ghost && /^(Arrow(Left|Right)|Home|End)$/.test(e.key) && !composing) {
      var forward = (e.key === "ArrowRight" || e.key === "End") && !e.shiftKey;
      acceptGhost();
      if (!forward) return; // the caret goes where the key says
      e.preventDefault();
      els.address.setSelectionRange(els.address.value.length, els.address.value.length);
      requestSuggestions();
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (suggestions.length || ghost) {
        showTyped();
        mayComplete = false;
        closeSuggestions();
        return;
      }
      closeSuggestions();
      setDraft(null);
      els.address.value = state ? addressText(state.url, false) : "";
      els.address.blur();
      MB.send({ cmd: "focusPage" });
    }
  });

  els.address.addEventListener("blur", function () {
    // A click on a suggestion moves focus to the list first; give it time.
    typing = false;
    clearTimeout(blurTimer);
    blurTimer = setTimeout(function () {
      if (hasKeyboard()) return;
      closeSuggestions();
      syncAddress();
    }, 220);
  });

  // Escape closes a panel. Fields and the New Tab customize drawer have their own. The program sees
  // the other shortcuts before any page (src/keys.rs).
  window.addEventListener("keydown", function (e) {
    if (e.key !== "Escape" || e.ctrlKey || e.metaKey || e.altKey) return;
    if (/^(INPUT|TEXTAREA)$/.test(e.target.tagName)) return;
    var drawer = $("ntp-drawer");
    if (!drawer || drawer.hidden) MB.send({ cmd: "shortcut", action: "escape" });
  }, true);

  // Toolbar & status-pills right-click context menu (address input keeps native text menu).
  var TOOLBAR_CTX_MAP = {
    "downloads": "downloads",
    "new-private": "privateWindow",
    "stats-btn": "stats",
    "bookmarks-btn": "bookmarks",
    "split-btn": "splitView",
    "sidebar-toggle": "sidebar",
    "tab-count": "tabCount",
    "capture": "capture",
    "time-machine": "timeMachine",
    "zoom": "zoom",
    "tab-search": "tabSearch",
    "home": "home",
    "shield": "shield",
    "star": "star",
    "sleep-indicator": "sleepIndicator",
    "energy-indicator": "energyIndicator",
  };
  var TOOLBAR_CTX_SELECTOR = "#" + Object.keys(TOOLBAR_CTX_MAP).join(", #");

  function onToolbarContextMenu(e) {
    var target = e.target;
    if (
      target &&
      ((target.closest && target.closest("#address")) ||
        target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA")
    ) {
      return;
    }
    var btn = target && target.closest ? target.closest(TOOLBAR_CTX_SELECTOR) : null;
    var key = btn ? TOOLBAR_CTX_MAP[btn.id] || null : null;
    e.preventDefault();
    e.stopPropagation();
    if (state.app) return;
    MB.send({ cmd: "toolbarContextMenu", button: key, x: e.clientX, y: e.clientY });
  }
  els.toolRow.addEventListener("contextmenu", onToolbarContextMenu);
  els.statusPills.addEventListener("contextmenu", onToolbarContextMenu);
  els.profileBadge.addEventListener("click", function () { MB.send({ cmd: "profile", act: "show" }); });

  // No browser context menu on the bar itself (text fields keep theirs).
  // A file that is dropped on a field: WebKit writes its address there, and nothing else happens.
  document.addEventListener("input", function (e) {
    var dropped = e.inputType === "insertFromDrop" && e.target.matches("[data-address]") && e.target.value;
    if (!/^file:\/\/\/\S+$/.test(dropped || "")) return;
    e.target.value = "";
    MB.send({ cmd: "navigate", input: dropped });
  });

  document.addEventListener("contextmenu", function (e) {
    if (e.target.tagName !== "INPUT" && e.target.tagName !== "TEXTAREA") e.preventDefault();
  });

  // ------------------------------------------------------------------
  // Live language switching
  // ------------------------------------------------------------------

  window.mbOnLocaleChange = function () {
    lastUpdateVersion = null;
    barKey = "";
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

  // The panel takes the keyboard, so it stays closed while an address or a search is being typed.
  // The ring on the button still shows the progress.
  function showDownloads() {
    var field = document.hasFocus() && document.activeElement;
    if (field && /^(INPUT|TEXTAREA)$/.test(field.tagName)) return;
    if (!lastActivePanel && !suggestions.length) openPanel("downloads", els.downloads);
  }

  window.mb = {
    update: update,
    openNtpCustomize: function () { window.mbNtp.openCustomize(); },
    openMenu: function () { openMenu(true, false); },
    focusMenuButton: function () { els.mainMenu.focus(); },
    renameGroup: startGroupRename,
    setLocale: function (strings, meta) {
      MB.setLocale(strings, meta);
      if (state) update(state);
    },
    focusAddress: function () {
      els.address.focus();
      syncAddress();
      els.address.select();
    },
    // The tab went to another page. Unless the person asked for it, what they are typing stays.
    dropDraft: function (id, commanded) {
      if (id !== addressTab) return;
      if (window.mbNtp) window.mbNtp.dropSearch();
      if (draft === null) return;
      if (!commanded && hasKeyboard()) {
        MB.sendDraft(id, "omnibox", draft);
        return;
      }
      draft = null;
      closeSuggestions();
      syncAddress();
    },
    // Where the dragged tab of this window would go now.
    tabLands: function (lands) { if (drag) showLanding(drag, lands); },
    tabOver: tabOver,
    blurAddress: function () {
      suggestions = [];
      selected = -1;
      completion = null;
      dropGhost();
      els.address.blur();
    },
    // The answer for the text `asked`. `found` is the address to complete in the bar, if any: { text, url }.
    setSuggestions: function (items, found, asked) {
      if (!hasKeyboard()) {
        closeSuggestions();
        return;
      }
      if (asked !== undefined && asked !== draft) return; // the next answer is on its way
      if (selected > 0) showTyped();
      suggestions = Array.isArray(items) ? items : [];
      selected = suggestions.length ? 0 : -1;
      completion = found && mayComplete ? found : null;
      if (ghost && completion && completion.text === ghost.text) {
        ghost.url = completion.url;
        return;
      }
      dropGhost();
      showGhost();
    },
    suggestionsClosed: function () {
      if (selected > 0) setDraft(els.address.value); // what the bar shows is what Enter opens
      suggestions = [];
      selected = -1;
    },
    quietTips: quietTips,
    openPanel: function (name) {
      openPanel(name, PANEL_BUTTONS[name]);
    },
    pressButton: function (key) { if (MORE_BUTTONS[key]) MORE_BUTTONS[key].click(); },
    onDownloadStarted: showDownloads,
    onDownloadComplete: showDownloads,
  };

  MB.send({ cmd: "ready" });
})();
