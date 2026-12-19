// Top bar controller. Renders the state pushed by Rust (window.mb.update)
// and turns clicks and keys into IPC commands. No framework, no build step.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var els = {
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
    sleep: $("sleep-indicator"),
    sleepCount: $("sleep-count"),
    progress: $("progress-fill"),
    spacer: $("tab-spacer"),
  };

  var state = null;
  var tabEls = new Map();
  var lastLoading = { id: null, loading: false };

  var ICON_MOON = '<svg class="icon" viewBox="0 0 16 16"><path d="M13 9.6A5.5 5.5 0 0 1 6.4 3a5.5 5.5 0 1 0 6.6 6.6Z"/></svg>';
  var ICON_DIAMOND = '<svg class="icon" viewBox="0 0 16 16"><path d="M8 2.8 13.2 8 8 13.2 2.8 8Z"/></svg>';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';

  MB.applyI18n();

  // ------------------------------------------------------------------
  // Rendering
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
      '<button class="tab-close" tabindex="-1">' + ICON_CLOSE + "</button>";
    var close = el.querySelector(".tab-close");
    close.setAttribute("title", MB.t("chrome.closeTab"));
    close.setAttribute("aria-label", MB.t("chrome.closeTab"));
    return el;
  }

  function renderIcon(iconEl, tab) {
    var kind = tab.loading && tab.state !== "sleeping" ? "loading" : MB.isInternal(tab.url) ? "internal" : "site";
    var letter = MB.monogram(tab.title, tab.url);
    var key = kind + ":" + letter;
    if (iconEl.dataset.key === key) return;
    iconEl.dataset.key = key;
    iconEl.className = "tab-icon " + kind;
    if (kind === "loading") {
      iconEl.innerHTML = '<span class="spinner"></span>';
    } else if (kind === "internal") {
      iconEl.innerHTML = ICON_DIAMOND;
    } else {
      iconEl.textContent = letter;
      iconEl.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(tab.url) || letter)));
    }
  }

  function renderTabs() {
    var seen = new Set();
    var prev = null;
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
      el.title = tooltip;
      var titleEl = el.querySelector(".tab-title");
      if (titleEl.textContent !== title) titleEl.textContent = title;
      renderIcon(el.querySelector(".tab-icon"), tab);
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
    var activeEl = tabEls.get(state.activeId);
    if (activeEl && activeEl.scrollIntoView) activeEl.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  function renderToolbar() {
    els.back.disabled = !state.canGoBack;
    els.forward.disabled = !state.canGoForward;
    els.reload.classList.toggle("loading", !!state.loading);
    var reloadLabel = MB.t(state.loading ? "chrome.stop" : "chrome.reload");
    els.reload.title = reloadLabel;
    els.reload.setAttribute("aria-label", reloadLabel);
    els.home.hidden = !state.appearance.showHomeButton;

    if (document.activeElement !== els.address) {
      els.address.value = addressText(state.url);
    }
    els.security.dataset.state = state.security;
    var secKey = { secure: "chrome.secure", insecure: "chrome.insecure", internal: "chrome.internal", none: "chrome.search" }[state.security];
    els.security.title = MB.t(secKey || "chrome.search");

    var showIndicator = state.appearance.showMemoryIndicator && state.memorySaver;
    els.sleep.hidden = !showIndicator;
    els.sleep.classList.toggle("empty", state.sleepingCount === 0);
    els.sleepCount.textContent = String(state.sleepingCount);
    els.sleep.title = MB.plural("chrome.sleepingTabs", state.sleepingCount);
  }

  // The New Tab page shows an empty address bar with the placeholder.
  function addressText(url) {
    if (!url) return "";
    if (MB.isInternal(url) && /:\/\/newtab\/?$/.test(url)) return "";
    return url;
  }

  function renderProgress() {
    var fill = els.progress;
    var loading = !!state.loading;
    var sameTab = lastLoading.id === state.activeId;
    if (loading && (!lastLoading.loading || !sameTab)) {
      fill.style.transition = "none";
      fill.style.opacity = "1";
      fill.style.transform = "scaleX(0.04)";
      void fill.offsetWidth; // commit the start position
      fill.style.transition = "transform 6s cubic-bezier(0.08, 0.6, 0.2, 1)";
      fill.style.transform = "scaleX(0.86)";
    } else if (!loading && lastLoading.loading && sameTab) {
      fill.style.transition = "transform 160ms ease, opacity 260ms ease 140ms";
      fill.style.transform = "scaleX(1)";
      fill.style.opacity = "0";
    } else if (!loading && !sameTab) {
      fill.style.transition = "none";
      fill.style.opacity = "0";
    }
    lastLoading = { id: state.activeId, loading: loading };
  }

  function update(next) {
    state = next;
    MB.applyAppearance(state.appearance);
    renderTabs();
    renderToolbar();
    renderProgress();
  }

  // ------------------------------------------------------------------
  // Input
  // ------------------------------------------------------------------

  function tabIdFrom(target) {
    var el = target.closest && target.closest(".tab");
    return el ? Number(el.dataset.id) : null;
  }

  els.tabs.addEventListener("mousedown", function (e) {
    if (e.button !== 0 || e.target.closest(".tab-close")) return;
    var id = tabIdFrom(e.target);
    if (id !== null && id !== (state && state.activeId)) MB.send({ cmd: "activateTab", id: id });
  });

  els.tabs.addEventListener("click", function (e) {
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
  els.settings.addEventListener("click", function () { MB.send({ cmd: "openSettings" }); });
  els.sleep.addEventListener("click", function () { MB.send({ cmd: "sleepInactiveTabs" }); });

  els.omnibox.addEventListener("submit", function (e) {
    e.preventDefault();
    var input = els.address.value.trim();
    if (!input) return;
    MB.send({ cmd: "navigate", input: input });
    els.address.blur();
  });

  els.address.addEventListener("focus", function () {
    // Select everything on focus, like every other browser.
    setTimeout(function () { els.address.select(); }, 0);
  });

  els.address.addEventListener("keydown", function (e) {
    if (e.key === "Escape") {
      e.preventDefault();
      els.address.value = state ? addressText(state.url) : "";
      els.address.blur();
      MB.send({ cmd: "focusPage" });
    }
  });

  els.address.addEventListener("blur", function () {
    if (state) els.address.value = addressText(state.url);
  });

  // Shortcuts while the top bar has focus.
  window.addEventListener("keydown", function (e) {
    var action = mbResolveShortcut(e, MB.isMac);
    if (!action) return;
    e.preventDefault();
    e.stopPropagation();
    MB.send({ cmd: "shortcut", action: action });
  }, true);

  // No browser context menu on the bar itself (text fields keep theirs).
  document.addEventListener("contextmenu", function (e) {
    if (e.target !== els.address) e.preventDefault();
  });

  // ------------------------------------------------------------------
  // API used by Rust
  // ------------------------------------------------------------------

  window.mb = {
    update: update,
    focusAddress: function () {
      els.address.focus();
      els.address.select();
    },
  };

  MB.send({ cmd: "ready" });
})();
