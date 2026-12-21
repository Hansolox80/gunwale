// Top bar controller. Renders the state pushed by Rust (window.mb.update)
// and turns clicks and keys into IPC commands. No framework, no build step.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var els = {
    top: $("top"),
    tabs: $("tabs"),
    newTab: $("new-tab"),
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
    downloads: $("downloads"),
    ring: document.querySelector("#downloads .ring circle"),
    bookmarksBar: $("bookmarks-bar"),
    privateBadge: $("private-badge"),
    newPrivate: $("new-private"),
    updatePill: $("update-pill"),
    updateOpen: $("update-open"),
    updateDismiss: $("update-dismiss"),
    sleep: $("sleep-indicator"),
    sleepCount: $("sleep-count"),
    progress: $("progress-fill"),
    spacer: $("tab-spacer"),
  };

  var state = null;
  var tabEls = new Map();
  var lastLoading = { id: null, loading: false };
  var lastActiveId = null;
  var lastChromeH = null;
  var lastFullscreen = null;
  var lastPrivate = null;
  var lastTabsLayoutKey = "";
  var lastWindowWidth = window.innerWidth;
  var lastUpdateVersion = null;
  var barKey = "";
  var resizeTimer = null;
  var suggestTimer = null;
  var progressCleanupTimer = null;
  // Address bar suggestions (list owned by Rust, highlighted index here).
  var suggestions = [];
  var selected = -1;
  var typed = "";
  var blurTimer = null;

  var ICON_DIAMOND = '<svg class="icon" viewBox="0 0 16 16"><path d="M8 2.8 13.2 8 8 13.2 2.8 8Z"/></svg>';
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
      iconEl.innerHTML = ICON_DIAMOND;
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

  function renderTabs() {
    var seen = new Set();
    var prev = null;
    var layoutParts = [
      String(state.tabs.length),
      String(state.activeId),
      String(lastWindowWidth),
      state.appearance.layout || "",
      state.appearance.density || "",
    ];
    state.tabs.forEach(function (tab) {
      seen.add(tab.id);
      var el = tabEls.get(tab.id);
      if (!el) {
        el = createTabEl(tab.id);
        tabEls.set(tab.id, el);
      }
      var title = displayTitle(tab);
      var active = tab.id === state.activeId;
      el.classList.toggle("active", active);
      el.classList.toggle("pinned", !!tab.pinned);
      el.classList.toggle("sleeping", tab.state === "sleeping");
      el.setAttribute("aria-selected", active ? "true" : "false");
      var tooltip = title;
      if (tab.state === "sleeping") tooltip += "\n" + MB.t("chrome.sleepingTab");
      if (el.title !== tooltip) el.title = tooltip;
      if (el._title.textContent !== title) el._title.textContent = title;
      renderIcon(el._icon, tab, tab.loading && tab.state !== "sleeping");
      renderAudio(el._audio, tab);
      layoutParts.push(
        String(tab.id) + ":" + (tab.pinned ? "1" : "0") + ":" + ((tab.audio || tab.muted) ? "1" : "0") + ":" + title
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
    if (state.activeId !== lastActiveId) {
      lastActiveId = state.activeId;
      var activeEl = tabEls.get(state.activeId);
      if (activeEl && activeEl.scrollIntoView) activeEl.scrollIntoView({ block: "nearest", inline: "nearest" });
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
    }, 80);
  });

  // ------------------------------------------------------------------
  // Toolbar
  // ------------------------------------------------------------------

  function renderToolbar() {
    els.back.disabled = !state.canGoBack;
    els.forward.disabled = !state.canGoForward;
    els.reload.classList.toggle("loading", !!state.loading);
    var reloadLabel = MB.t(state.loading ? "chrome.stop" : "chrome.reload");
    els.reload.title = reloadLabel;
    els.reload.setAttribute("aria-label", reloadLabel);
    els.reload.disabled = !!state.newTab;
    els.home.hidden = !state.appearance.showHomeButton;

    if (document.activeElement !== els.address) {
      els.address.value = addressText(state.url);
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
    els.shield.hidden = !sh;
    if (sh) {
      els.shield.classList.toggle("active", sh.active);
      els.shield.classList.toggle("paused", !sh.active);
      els.shield.classList.toggle("blocking", sh.active && sh.blocked > 0);
      els.shieldCount.textContent = sh.active && sh.blocked > 0 ? String(sh.blocked > 99 ? "99+" : sh.blocked) : "";
      var label = sh.active ? MB.plural("chrome.blocker", sh.blocked) : MB.t("chrome.blockerPaused");
      els.shield.title = label;
      els.shield.setAttribute("aria-label", label);
    }

    // Star.
    els.star.hidden = !state.bookmarkable;
    els.star.classList.toggle("on", !!state.bookmarked);
    var starLabel = MB.t(state.bookmarked ? "chrome.editBookmark" : "chrome.bookmarkPage");
    els.star.title = starLabel;
    els.star.setAttribute("aria-label", starLabel);

    // Downloads.
    var dl = state.downloads;
    els.downloads.hidden = !dl.visible;
    els.downloads.classList.toggle("active", dl.active > 0);
    els.ring.style.strokeDashoffset = String(RING * (1 - (dl.active > 0 ? (dl.progress == null ? 0.25 : dl.progress) : 0)));
    var dlLabel = dl.active > 0 ? MB.plural("chrome.downloadsActive", dl.active) : MB.t("chrome.downloads");
    els.downloads.title = dlLabel;
    els.downloads.setAttribute("aria-label", dlLabel);

    var showIndicator = state.appearance.showMemoryIndicator && state.memorySaver;
    els.sleep.hidden = !showIndicator;
    els.sleep.classList.toggle("empty", state.sleepingCount === 0);
    els.sleepCount.textContent = String(state.sleepingCount);
    els.sleep.title = MB.plural("chrome.sleepingTabs", state.sleepingCount);

    // Private badge.
    els.privateBadge.hidden = !state.isPrivate;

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
  function addressText(url) {
    if (!url) return "";
    if (MB.isInternal(url) && /:\/\/newtab\/?$/.test(url)) return "";
    return url;
  }

  function renderBookmarksBar() {
    var show = !!state.appearance.showBookmarksBar;
    els.bookmarksBar.hidden = !show;
    if (!show) return;
    var key = JSON.stringify(state.bookmarksBar);
    if (key === barKey) return;
    barKey = key;
    var bar = els.bookmarksBar;
    bar.textContent = "";
    if (!state.bookmarksBar.length) {
      var empty = document.createElement("span");
      empty.className = "bm-empty";
      empty.textContent = MB.t("chrome.bookmarksEmpty");
      bar.appendChild(empty);
      return;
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
    var fs = !!state.fullscreen;
    if (fs !== lastFullscreen) {
      lastFullscreen = fs;
      if (fs) root.dataset.fullscreen = "";
      else delete root.dataset.fullscreen;
    }
    var isPriv = !!state.isPrivate;
    if (isPriv !== lastPrivate) {
      lastPrivate = isPriv;
      if (isPriv) root.dataset.private = "true";
      else delete root.dataset.private;
    }
    renderTabs();
    renderToolbar();
    renderBookmarksBar();
    renderProgress();
    if (window.mbNtp) window.mbNtp.render(state.newTab || null);
    if (!!state.newTab !== wasNtp && document.activeElement === els.address && !state.newTab) {
      els.address.value = addressText(state.url);
    }
  }

  // ------------------------------------------------------------------
  // Tab strip input: activate, close, middle click, menu, drag to reorder
  // ------------------------------------------------------------------

  function tabIdFrom(target) {
    var el = target.closest && target.closest(".tab");
    return el ? Number(el.dataset.id) : null;
  }

  var drag = null;

  els.tabs.addEventListener("mousedown", function (e) {
    if (e.button !== 0 || e.target.closest(".tab-close") || e.target.closest(".tab-audio")) return;
    var id = tabIdFrom(e.target);
    if (id === null) return;
    if (id !== (state && state.activeId)) MB.send({ cmd: "activateTab", id: id });
    var el = tabEls.get(id);
    drag = { id: id, el: el, startX: e.clientX, moved: false, pinned: el.classList.contains("pinned") };
  });

  window.addEventListener("mousemove", function (e) {
    if (!drag) return;
    var dx = e.clientX - drag.startX;
    if (!drag.moved && Math.abs(dx) < 6) return;
    if (!drag.moved) {
      drag.moved = true;
      drag.el.classList.add("dragging");
      els.tabs.classList.add("reordering");
    }
    drag.el.style.transform = "translateX(" + dx + "px)";
  });

  window.addEventListener("mouseup", function (e) {
    if (!drag) return;
    var d = drag;
    drag = null;
    if (!d.moved) return;
    d.el.classList.remove("dragging");
    els.tabs.classList.remove("reordering");
    d.el.style.transform = "";
    // Final index: count tabs (of the same group) whose centre is left of the pointer.
    var order = state.tabs.map(function (t) { return t.id; });
    var index = 0;
    state.tabs.forEach(function (t) {
      if (t.id === d.id) return;
      var el = tabEls.get(t.id);
      var r = el.getBoundingClientRect();
      if (r.left + r.width / 2 < e.clientX) index++;
    });
    if (order.indexOf(d.id) !== index) MB.send({ cmd: "moveTab", id: d.id, index: index });
  });

  els.tabs.addEventListener("click", function (e) {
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
    var id = tabIdFrom(e.target);
    if (id === null) return;
    e.preventDefault();
    MB.send({ cmd: "tabContextMenu", id: id, x: e.clientX, y: e.clientY });
  });

  // Vertical wheel scrolls the tab strip horizontally.
  els.tabs.addEventListener("wheel", function (e) {
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      els.tabs.scrollLeft += e.deltaY;
      e.preventDefault();
    }
  }, { passive: false });

  // Double-click on empty tab strip space opens a tab.
  els.spacer.addEventListener("dblclick", function () {
    MB.send({ cmd: "newTab" });
  });

  els.newTab.addEventListener("click", function () { MB.send({ cmd: "newTab" }); });
  els.back.addEventListener("click", function () { MB.send({ cmd: "back" }); });
  els.forward.addEventListener("click", function () { MB.send({ cmd: "forward" }); });
  els.reload.addEventListener("click", function () {
    MB.send({ cmd: state && state.loading ? "stop" : "reload" });
  });
  els.home.addEventListener("click", function () { MB.send({ cmd: "home" }); });
  els.newPrivate.addEventListener("click", function () { MB.send({ cmd: "newPrivateWindow" }); });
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
      els.address.value = state ? addressText(state.url) : "";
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
        if (state) els.address.value = addressText(state.url);
      }
    }, 220);
  });

  // Shortcuts while the top bar has focus.
  window.addEventListener("keydown", function (e) {
    var action = mbResolveShortcut(e, MB.isMac);
    if (!action) return;
    if (action === "escape") {
      // Fields handle their own Escape; elsewhere it closes popovers.
      if (e.target === els.address || (e.target.tagName === "INPUT")) return;
      MB.send({ cmd: "shortcut", action: action });
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    MB.send({ cmd: "shortcut", action: action });
  }, true);

  // No browser context menu on the bar itself (text fields keep theirs).
  document.addEventListener("contextmenu", function (e) {
    if (e.target.tagName !== "INPUT") e.preventDefault();
  });

  // ------------------------------------------------------------------
  // Live language switching
  // ------------------------------------------------------------------

  window.mbOnLocaleChange = function () {
    lastUpdateVersion = null;
    barKey = "";
    lastTabsLayoutKey = "";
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
    },
  };

  MB.send({ cmd: "ready" });
})();
