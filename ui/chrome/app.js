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
    tabCount: $("tab-count"),
    bookmarksBtn: $("bookmarks-btn"),
    splitBtn: $("split-btn"),
    capture: $("capture"),
    timeMachine: $("time-machine"),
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
    settings: $("settings"),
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

  var ICON_INTERNAL_LOGO = '<svg class="internal-logo" aria-hidden="true"><use href="#ship-mark-small"/></svg>';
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

  var reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

  function motionEnabled() {
    var look = document.documentElement.dataset;
    return !reduceMotion.matches && look.energySaver !== "true" &&
      (look.motion === "smooth" || look.motion === "snappy");
  }

  // A quick click often ends before :active gets its first paint.
  document.addEventListener("click", function (event) {
    var button = event.target.closest && event.target.closest(".icon-btn, .win-btn");
    if (!button || button.disabled || !motionEnabled()) return;
    var icon = button.querySelector("svg:not(.ring)");
    if (!icon || !icon.animate) return;
    if (button === els.winMax) icon = button.querySelector(document.documentElement.dataset.maximized ? ".win-icon-restore" : ".win-icon-max");
    icon.animate([
      { transform: "scale(0.72)" },
      { transform: "scale(1.16)", offset: 0.55 },
      { transform: "scale(1)" }
    ], { duration: document.documentElement.dataset.motion === "smooth" ? 280 : 150, easing: "ease-out" });
  }, true);

  function animateTab(el, entering) {
    var name = entering ? "mb-tab-enter" : "mb-tab-exit";
    function finish(event) {
      if (event && (event.target !== el || event.animationName !== name)) return;
      clearTimeout(fallback);
      el.removeEventListener("animationend", finish);
      el.removeEventListener("animationcancel", finish);
      el.classList.remove(name);
      if (!entering) {
        el.remove();
        scheduleTitlebarMetrics();
      }
    }
    el.classList.add(name);
    el.addEventListener("animationend", finish);
    el.addEventListener("animationcancel", finish);
    // Hidden views may never start the animation.
    var fallback = setTimeout(finish, entering ? 400 : 250);
  }

  // Keep a closing tab in its old slot until it fades, outside the live tab order.
  function nextLive(prev) {
    var node = prev ? prev.nextSibling : els.tabs.firstChild;
    while (node && node.inert) node = node.nextSibling;
    return node;
  }

  function renderTabs() {
    var motion = motionEnabled();
    var difference = state.tabs.length - tabEls.size;
    var enter = motion && tabEls.size > 0 && difference === 1;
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
      seen.add(state.tabs[ti].id);
      var tgid = state.tabs[ti].groupId;
      if (tgid != null && groupsById.has(tgid)) {
        memberCounts.set(tgid, (memberCounts.get(tgid) || 0) + 1);
      }
    }
    tabEls.forEach(function (el, id) {
      if (seen.has(id)) return;
      tabEls.delete(id);
      if (motion && difference === -1 && !el.hidden) {
        el.inert = true;
        el.classList.remove("mb-tab-enter");
        animateTab(el, false);
      } else {
        el.remove();
      }
    });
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
        var expectedChip = nextLive(prev);
        if (expectedChip !== chip) els.tabs.insertBefore(chip, expectedChip);
        prev = chip;
      }

      var el = tabEls.get(tab.id);
      var opening = !el && enter;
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
      el.classList.toggle("in-split", inSplit);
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
      var expectedNext = nextLive(prev);
      if (expectedNext !== el) els.tabs.insertBefore(el, expectedNext);
      if (opening && !el.hidden) animateTab(el, true);
      // Switching between existing tabs does not create a new tab element.
      if (motion && active && lastActiveId !== null && lastActiveId !== tab.id &&
          difference === 0 && !drag && el._icon.animate) {
        el._icon.animate([
          { transform: "translateY(5px) scale(0.76)", opacity: 0.45 },
          { transform: "translateY(-2px) scale(1.1)", offset: 0.6 },
          { transform: "none", opacity: 1 }
        ], { duration: document.documentElement.dataset.motion === "smooth" ? 260 : 130, easing: "ease-out" });
      }
      prev = el;
    });
    groupChipEls.forEach(function (chip, gid) {
      if (!seenGroups.has(gid)) {
        if (renamingGroupId === gid) renamingGroupId = null;
        chip.remove();
        groupChipEls.delete(gid);
      }
    });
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

  var sidebarSlide = null;

  // Keep the full row layout while the edge moves. Only the clipping boundary
  // changes per frame, including on New Tab where there is no page above it.
  function slideSidebar(root, expanded, from, to, duration) {
    var side = state.appearance.layout;
    function cut(width) {
      var inset = Math.max(0, expanded - width) + "px";
      return side === "sidebarRight" ? "inset(0 0 0 " + inset + ")" : "inset(0 " + inset + " 0 0)";
    }
    root.dataset.sidebarSliding = "";
    root.style.setProperty("--slide-width", expanded + "px");
    delete root.dataset.sidebarCollapsed;
    var animation = els.sidebar.animate([{ clipPath: cut(from) }, { clipPath: cut(to) }],
      { duration: duration, easing: "cubic-bezier(0.22, 1, 0.36, 1)", fill: "both" });
    sidebarSlide = { animation: animation, from: from, to: to };
    animation.onfinish = function () {
      if (!sidebarSlide || sidebarSlide.animation !== animation) return;
      sidebarSlide = null;
      animation.cancel();
      delete root.dataset.sidebarSliding;
      root.style.removeProperty("--slide-width");
      if (lastSidebarLook === "collapsed") root.dataset.sidebarCollapsed = "true";
      scheduleTitlebarMetrics();
    };
  }

  function paintSidebar() {
    var root = document.documentElement;
    var a = state.appearance || {};
    var rail = opensOnHover();
    var look = rail ? "rail" : a.sidebarCollapsed ? "collapsed" : "";
    var changed = look !== lastSidebarLook;
    var previousWidth = lastSidebarWidth;
    if (sidebarSlide && (changed || !motionEnabled() || !isSidebarLayout(a.layout) || sidebarDrag)) {
      var progress = sidebarSlide.animation.effect.getComputedTiming().progress || 0;
      previousWidth = sidebarSlide.from + (sidebarSlide.to - sidebarSlide.from) * progress;
      sidebarSlide.animation.cancel();
      sidebarSlide = null;
      delete root.dataset.sidebarSliding;
      root.style.removeProperty("--slide-width");
      if (look === "collapsed") root.dataset.sidebarCollapsed = "true";
    }
    if (changed) {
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
    if (changed && previousWidth > 0 && state.sidebarSlideMs && motionEnabled() && els.sidebar.animate) {
      slideSidebar(root, a.sidebarWidth, previousWidth, state.sidebarWidth, state.sidebarSlideMs);
    }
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
      if (els.statusPills.parentNode !== els.toolRow) els.toolRow.insertBefore(els.statusPills, els.tabSearch);
      if (els.windowControls.parentNode !== els.toolRow) els.toolRow.appendChild(els.windowControls);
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
    els.sidebarToggle.hidden = !(tb.sidebar || isSidebarLayout(a.layout));
    els.bookmarksBtn.hidden = !tb.bookmarks;
    els.capture.hidden = !tb.capture;
    els.capture.disabled = !!state.newTab;
    els.timeMachine.hidden = !tb.timeMachine || !!state.isPrivate;
    els.timeMachine.classList.toggle("has-snapshots", !!state.hasSnapshots);
    els.splitBtn.hidden = !tb.splitView;
    els.splitBtn.classList.toggle("on", !!state.split);
    els.splitBtn.disabled = tabs < 2 && !state.split;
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

    // Saved passwords key icon (visible only when site has saved logins).
    els.pwKey.hidden = !state.hasSavedPasswords;

    // Blocker shield.
    var sh = state.shield;
    els.shield.hidden = !sh || !showShieldBtn;
    if (sh && showShieldBtn) {
      els.shield.classList.toggle("paused", !sh.active);
      // A window that the site tried to open by itself counts with the blocker off, too.
      var shCount = sh.blocked > 0 ? String(sh.blocked > 99 ? "99+" : sh.blocked) : "";
      setText(els.shieldCount, shCount);
      var label = sh.active || shCount ? MB.plural("chrome.blocker", sh.blocked) : MB.t("chrome.blockerPaused");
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
        } else if (!firstTab) {
          MB.send({ cmd: "newTabInGroup", groupId: gid });
        } else {
          MB.send({ cmd: "toggleTabGroup", id: gid });
        }
      }
      return;
    }
    var b = e.target.closest(".bm");
    if (b) MB.openLink(e, b.dataset.url);
  });
  els.bookmarksBar.addEventListener("auxclick", function (e) {
    var b = e.target.closest(".bm");
    if (b && e.button === 1) MB.openLink(e, b.dataset.url);
  });
  function openBookmarkMenu(e) {
    var b = e.target.closest(".bm");
    if (!b) return;
    e.preventDefault();
    var r = b.getBoundingClientRect();
    MB.send({ cmd: "toolbarContextMenu", bookmark: b.dataset.url, x: r.left, y: r.bottom });
  }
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

  function update(next) {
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
        // It covers the next page until that is drawn. This view gets small then.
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
    if (!state.newTab) window.mbNtp.render(null, state.activeId);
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
  var dropLineEl = null;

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

  function clearDragIndicators() {
    groupChipEls.forEach(function (chip) {
      chip.classList.remove("drop-target");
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
        var localY = Math.max(0, Math.round(lineCoord - tabsRect.top + els.tabs.scrollTop));
        line.style.top = localY + "px";
        line.style.left = "";
      } else {
        var localX = Math.max(0, Math.round(lineCoord - tabsRect.left + els.tabs.scrollLeft));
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

  // A click on the tab that is already open takes its page to the top, and back (Rust decides).
  // It waits for the time of a double click, which means something else.
  var againTimer = 0;
  els.tabs.addEventListener("mousedown", function (e) {
    cancelTabHover(true);
    clearTimeout(againTimer);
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
      dropChipGroupId: null,
      dropGroupId: null,
      targetIndex: null,
    };
  });

  // The tab to put beside the dragged one: the one that was active, or else the first. The New Tab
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
    var dist = drag.vertical ? (e.clientY - drag.startY) : (e.clientX - drag.startX);
    if (!drag.moved && Math.abs(dist) < 6) return;
    if (!drag.moved) {
      drag.moved = true;
      drag.el.classList.add("dragging");
      els.tabs.classList.add("reordering");
    }
    drag.el.style.transform = drag.vertical ? "translateY(" + dist + "px)" : "translateX(" + dist + "px)";
    var canSplit = !!(state && state.appearance && state.appearance.allowDragSplit);
    var nearRight = canSplit && e.clientX >= window.innerWidth - 72 && splitPartner(drag) !== null;
    drag.splitEdge = nearRight ? "right" : null;
    els.splitDropCue.hidden = !nearRight;
    if (nearRight) {
      clearDragIndicators();
      drag.dropChipGroupId = null;
      drag.dropGroupId = null;
    } else {
      updateDragDropTarget(drag, e.clientX, e.clientY);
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
    drag = null;
    els.splitDropCue.hidden = true;
    if (!d.moved) {
      clearDragIndicators();
      if (d.prevActiveId === d.id && e.detail === 1) {
        againTimer = setTimeout(function () {
          if (state && state.activeId === d.id) MB.send({ cmd: "activateTab", id: d.id, again: true });
        }, 300);
      }
      return;
    }
    var drop = d.splitEdge ? null : updateDragDropTarget(d, e.clientX, e.clientY);
    clearDragIndicators();
    d.el.classList.remove("dragging");
    els.tabs.classList.remove("reordering");
    d.el.style.transform = "";
    if (d.splitEdge) {
      var partnerId = splitPartner(d);
      var first = partnerId === d.prevActiveId;
      MB.send({
        cmd: "enterSplitView",
        primary: first ? partnerId : d.id,
        secondary: first ? d.id : partnerId,
        orientation: "horizontal",
      });
      return;
    }
    if (!state || !Array.isArray(state.tabs) || !drop) return;
    var draggedTab = null;
    var order = [];
    for (var ti = 0; ti < state.tabs.length; ti++) {
      order.push(state.tabs[ti].id);
      if (state.tabs[ti].id === d.id) draggedTab = state.tabs[ti];
    }
    var oldGroupId = (draggedTab && draggedTab.groupId != null) ? draggedTab.groupId : null;
    if (!d.pinned && drop.dropChipGroupId != null) {
      MB.send({ cmd: "moveTabToGroup", id: d.id, groupId: drop.dropChipGroupId, index: null });
    } else if (!d.pinned && drop.dropGroupId !== oldGroupId) {
      MB.send({ cmd: "moveTabToGroup", id: d.id, groupId: drop.dropGroupId, index: drop.index });
    } else if (drop.index != null && order.indexOf(d.id) !== drop.index) {
      MB.send({ cmd: "moveTab", id: d.id, index: drop.index });
    }
  });

  window.addEventListener("blur", function () {
    winDrag = null;
    cancelTabHover(true);
    clearDragIndicators();
    els.splitDropCue.hidden = true;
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
  els.settings.addEventListener("click", function () { MB.send({ cmd: "openSettings" }); });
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
    if (r.width === 0) r = els.settings.getBoundingClientRect();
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

  els.address.addEventListener("focus", function () {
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
    onDownloadStarted: showDownloads,
    onDownloadComplete: showDownloads,
  };

  MB.send({ cmd: "ready" });
})();
