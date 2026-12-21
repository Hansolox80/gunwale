// The overlay view: one small privileged page that renders whichever panel
// Rust asks for (address bar suggestions, find bar, tab search, hover card,
// bookmark / blocker / downloads popovers). Rust pushes content with
// window.ov.show(); the page lays it out at the given width and reports its
// height, and only then is the view placed and shown.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var panel = document.getElementById("panel");
  var icons = document.getElementById("icons").content;

  var current = null; // content of the panel on screen
  var width = 320;
  var selected = -1; // highlighted suggestion
  var findTimer = null;
  var tabSearchTimer = null;
  var lastHeight = 0;
  var shieldRefs = null;
  var dlRefs = null;
  var tsRefs = null;

  var GROUP_COLORS = {
    blue: true,
    purple: true,
    pink: true,
    red: true,
    orange: true,
    yellow: true,
    green: true,
    teal: true,
    gray: true,
  };

  function groupColorVar(color) {
    var key = typeof color === "string" ? color.toLowerCase() : "";
    return "var(--group-" + (GROUP_COLORS[key] ? key : "gray") + ")";
  }

  function icon(name) {
    var node = icons.querySelector('[data-icon="' + name + '"]');
    return node ? node.cloneNode(true) : el("span");
  }

  function button(cls, label, onClick) {
    var b = el("button", cls, label);
    b.type = "button";
    b.addEventListener("click", onClick);
    return b;
  }

  function iconButton(name, titleKey, onClick) {
    var b = el("button", "icon-btn");
    b.type = "button";
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.appendChild(icon(name));
    b.addEventListener("click", onClick);
    return b;
  }

  function triggerPopEnter() {
    panel.classList.remove("mb-pop-enter");
    void panel.offsetWidth;
    panel.classList.add("mb-pop-enter");
  }

  // Explicit close (Escape, a button): the keyboard goes back to the page.
  function close() {
    current = null; // the blur that follows must not act on this panel
    MB.send({ cmd: "closeOverlay", focus: true });
  }

  // ------------------------------------------------------------------
  // Size reporting
  // ------------------------------------------------------------------

  function report() {
    if (!current) return;
    // offsetHeight returns the untransformed layout height (unaffected by
    // .mb-pop-enter scale) and still forces layout while the view is hidden.
    var h = Math.ceil(panel.offsetHeight || panel.getBoundingClientRect().height);
    if (h > 0 && h !== lastHeight) {
      lastHeight = h;
      MB.send({ cmd: "overlaySize", height: h });
    }
  }

  if (typeof ResizeObserver === "function") {
    new ResizeObserver(report).observe(panel);
  }

  // ------------------------------------------------------------------
  // Suggestions
  // ------------------------------------------------------------------

  function engineName(engine) {
    if (!engine || engine === "custom") return null;
    var key = "settings.privacy.engines." + engine;
    var name = MB.t(key);
    return name === key ? null : name;
  }

  function renderSuggestions(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    items.forEach(function (item, index) {
      var row = el("div", "suggestion");
      row.setAttribute("role", "option");
      row.dataset.index = String(index);

      var lead = el("span", "lead");
      var title;
      var detail = "";
      if (item.kind === "search") {
        lead.appendChild(icon("search"));
        title = item.title;
        var name = engineName(item.engine);
        detail = name ? MB.t("overlay.searchWith", { engine: name }) : MB.t("overlay.searchWeb");
      } else if (item.kind === "url") {
        lead.appendChild(icon("globe"));
        title = item.title;
        detail = MB.t("overlay.openAddress");
      } else {
        if (item.favicon && MB.isInternal(item.favicon)) {
          var img = new Image();
          img.alt = "";
          img.decoding = "async";
          img.addEventListener("load", function () { img.classList.add("loaded"); });
          img.addEventListener("error", function () { img.remove(); });
          img.src = item.favicon;
          lead.appendChild(img);
        }
        lead.appendChild(icon(item.kind === "bookmark" ? "star" : "clock"));
        title = item.title || item.url;
        detail = item.title ? displayUrl(item.url) : "";
      }
      row.appendChild(lead);
      row.appendChild(el("span", "title", title));
      row.appendChild(el("span", "detail", detail));

      // mousedown, not click: the address bar loses focus on mousedown and
      // would close the list before a click arrives.
      row.addEventListener("mousedown", function (e) {
        if (e.button !== 0) return;
        e.preventDefault();
        MB.send({ cmd: "navigate", input: item.url });
      });
      panel.appendChild(row);
    });
    select(items.length ? 0 : -1);
  }

  function displayUrl(url) {
    return String(url || "").replace(/^https?:\/\/(www\.)?/i, "").replace(/\/$/, "");
  }

  function select(index) {
    selected = index;
    panel.querySelectorAll(".suggestion").forEach(function (row) {
      row.classList.toggle("selected", Number(row.dataset.index) === index);
    });
  }

  // ------------------------------------------------------------------
  // Find bar
  // ------------------------------------------------------------------

  var findInput = null;
  var findCount = null;

  function sendFind(forward) {
    if (!findInput) return;
    MB.send({ cmd: "find", text: findInput.value, forward: forward });
  }

  function renderFind(content) {
    findInput = el("input", "find-input");
    findInput.type = "text";
    findInput.spellcheck = false;
    findInput.setAttribute("autocomplete", "off");
    findInput.placeholder = MB.t("overlay.findPlaceholder");
    findInput.setAttribute("aria-label", findInput.placeholder);
    findInput.value = content.text || "";
    findInput.addEventListener("input", function () {
      clearTimeout(findTimer);
      findTimer = setTimeout(function () { sendFind(true); }, 60);
    });
    findInput.addEventListener("keydown", function (e) {
      if (e.key === "Enter") {
        e.preventDefault();
        clearTimeout(findTimer);
        sendFind(!e.shiftKey);
      }
    });

    findCount = el("span", "find-count");
    findCount.setAttribute("aria-live", "polite");

    panel.appendChild(findInput);
    panel.appendChild(findCount);
    panel.appendChild(el("span", "find-sep"));
    panel.appendChild(iconButton("up", "overlay.findPrevious", function () { sendFind(false); }));
    panel.appendChild(iconButton("down", "overlay.findNext", function () { sendFind(true); }));
    panel.appendChild(iconButton("close", "overlay.close", function () { MB.send({ cmd: "findClose" }); }));
    setFindCount(content.total || 0, content.current || 0);
    focusFind();
  }

  function focusFind() {
    if (!findInput) return;
    findInput.focus();
    findInput.select();
  }

  function setFindCount(total, currentCount) {
    if (!findCount) return;
    var hasText = findInput && findInput.value.length > 0;
    if (!hasText) {
      findCount.textContent = "";
      findCount.classList.remove("none");
    } else if (total === 0) {
      findCount.textContent = MB.t("overlay.findNone");
      findCount.classList.add("none");
    } else {
      findCount.textContent = MB.t("overlay.findCount", { current: currentCount, total: total });
      findCount.classList.remove("none");
    }
  }

  // ------------------------------------------------------------------
  // Bookmark popover
  // ------------------------------------------------------------------

  function renderBookmark(content) {
    var head = el("div", "panel-head");
    head.appendChild(icon("star"));
    head.appendChild(el("h2", "panel-title", MB.t(content.isNew ? "overlay.bookmarkAdded" : "overlay.bookmarkEdit")));
    panel.appendChild(head);

    var label = el("label", "field-label", MB.t("overlay.bookmarkName"));
    var input = el("input", "field");
    input.type = "text";
    input.spellcheck = false;
    input.value = content.title || "";
    label.appendChild(input);
    panel.appendChild(label);

    function done() {
      MB.send({ cmd: "saveBookmark", title: input.value });
      close();
    }
    input.addEventListener("keydown", function (e) {
      if (e.key === "Enter") {
        e.preventDefault();
        done();
      }
    });

    var actions = el("div", "panel-actions");
    actions.appendChild(button("btn ghost", MB.t("overlay.remove"), function () {
      MB.send({ cmd: "removeBookmark", url: content.url });
      close();
    }));
    actions.appendChild(el("span", "spacer"));
    actions.appendChild(button("btn primary", MB.t("overlay.done"), done));
    panel.appendChild(actions);

    setTimeout(function () {
      input.focus();
      input.select();
    }, 0);
  }

  // ------------------------------------------------------------------
  // Blocker & privacy shield popover
  // ------------------------------------------------------------------

  function shieldModel(content) {
    var state = !content.enabled ? "off" : content.paused ? "paused" : "on";
    var host = content.host || "";
    var prot = (content.protections && typeof content.protections === "object") ? content.protections : {};
    var exc = (content.exceptions && typeof content.exceptions === "object") ? content.exceptions : {};

    var activeProtections = [];
    if (prot.resistFingerprinting && !exc.allowFingerprinting) {
      activeProtections.push({ id: "fp", key: "settings.privacy.resistFingerprinting" });
    }
    if (prot.blockWebgl && !exc.allowWebgl) {
      activeProtections.push({ id: "webgl", key: "settings.privacy.blockWebgl" });
    }
    if (prot.httpsOnly && !exc.allowHttp) {
      activeProtections.push({ id: "https", key: "settings.privacy.httpsOnly" });
    }
    if (prot.webrtcIpProtection) {
      activeProtections.push({ id: "webrtc", key: "settings.privacy.webrtcProtection" });
    }
    if (prot.stripTrackingParams) {
      activeProtections.push({ id: "strip", key: "settings.privacy.stripTracking" });
    }

    var exceptionRows = [];
    if (host) {
      if (prot.resistFingerprinting || exc.allowFingerprinting) {
        exceptionRows.push({
          field: "allowFingerprinting",
          key: "overlay.shieldAllowFingerprint",
          checked: !!exc.allowFingerprinting,
        });
      }
      if (prot.blockWebgl || exc.allowWebgl) {
        exceptionRows.push({
          field: "allowWebgl",
          key: "overlay.shieldAllowWebgl",
          checked: !!exc.allowWebgl,
        });
      }
      if (prot.httpsOnly || exc.allowHttp) {
        exceptionRows.push({
          field: "allowHttp",
          key: "overlay.shieldAllowHttp",
          checked: !!exc.allowHttp,
        });
      }
    }

    var structKey = [
      state,
      host,
      activeProtections.map(function (p) { return p.id; }).join(","),
      exceptionRows.map(function (r) { return r.field; }).join(","),
    ].join("|");

    return {
      state: state,
      host: host,
      exc: exc,
      activeProtections: activeProtections,
      exceptionRows: exceptionRows,
      structKey: structKey,
    };
  }

  function shieldStatusText(m) {
    if (m.state === "off") return MB.t("overlay.shieldOff");
    return MB.t(m.state === "paused" ? "overlay.shieldPaused" : "overlay.shieldOn", { host: m.host });
  }

  function renderShield(content) {
    var m = shieldModel(content);
    panel.dataset.state = m.state;

    var head = el("div", "panel-head");
    head.appendChild(icon("shield"));
    head.appendChild(el("h2", "panel-title", MB.t("overlay.shieldTitle")));
    panel.appendChild(head);

    var statusEl = el("p", "panel-text", shieldStatusText(m));
    panel.appendChild(statusEl);

    var blockedPageEl = null;
    var blockedTotalEl = null;
    var blockedNetEl = null;
    var blockedCosEl = null;
    if (m.state === "on") {
      var stat = el("div", "shield-stat");
      blockedPageEl = el("strong", "", MB.plural("overlay.shieldBlocked", content.blockedPage || 0));
      blockedTotalEl = el("span", "", MB.t("overlay.shieldSession", { count: content.blockedTotal || 0 }));
      var breakdown = el("div", "shield-breakdown");
      var netRow = el("div", "shield-break-row");
      netRow.appendChild(el("span", "", MB.t("overlay.blockedNetwork")));
      blockedNetEl = el("b", "", String(content.blockedNetwork || 0));
      netRow.appendChild(blockedNetEl);
      var cosRow = el("div", "shield-break-row");
      cosRow.appendChild(el("span", "", MB.t("overlay.blockedCosmetic")));
      blockedCosEl = el("b", "", String(content.blockedCosmetic || 0));
      cosRow.appendChild(blockedCosEl);
      breakdown.appendChild(netRow);
      breakdown.appendChild(cosRow);
      stat.appendChild(blockedPageEl);
      stat.appendChild(blockedTotalEl);
      stat.appendChild(breakdown);
      panel.appendChild(stat);
    }

    if (m.state === "on" && m.host) {
      panel.appendChild(button("btn shield-reload-btn", MB.t("overlay.reloadUnprotected"), function () {
        MB.send({ cmd: "reloadWithoutProtections" });
        close();
      }));
    }

    if (m.activeProtections.length) {
      var protBox = el("div", "shield-protections");
      protBox.appendChild(el("div", "ov-section-title", MB.t("overlay.shieldActiveProtections")));
      var tags = el("div", "shield-tags");
      m.activeProtections.forEach(function (p) {
        tags.appendChild(el("span", "shield-tag", MB.t(p.key)));
      });
      protBox.appendChild(tags);
      panel.appendChild(protBox);
    }

    var toggles = [];
    if (m.exceptionRows.length) {
      panel.appendChild(el("div", "ov-divider"));
      var excBox = el("div", "shield-exceptions");
      excBox.appendChild(el("div", "ov-section-title", MB.t("overlay.shieldPrivacyGroup")));
      m.exceptionRows.forEach(function (rowInfo) {
        var row = el("label", "ov-toggle-row");
        row.appendChild(el("span", "", MB.t(rowInfo.key)));
        var input = el("input", "switch");
        input.type = "checkbox";
        input.checked = rowInfo.checked;
        input.addEventListener("change", function () {
          var msg = { cmd: "setSiteException" };
          msg[rowInfo.field] = input.checked;
          MB.send(msg);
        });
        row.appendChild(input);
        excBox.appendChild(row);
        toggles.push({ field: rowInfo.field, input: input });
      });
      panel.appendChild(excBox);
    }

    var actions = el("div", "panel-actions");
    actions.appendChild(button("btn ghost", MB.t("overlay.shieldSettings"), function () {
      MB.send({ cmd: "openPage", page: "settings" });
      close();
    }));
    actions.appendChild(el("span", "spacer"));
    if (m.state !== "off" && m.host) {
      var paused = m.state === "paused";
      actions.appendChild(button(paused ? "btn primary" : "btn", MB.t(paused ? "overlay.shieldResume" : "overlay.shieldPause"),
        function () { MB.send({ cmd: "setSitePaused", paused: !paused }); }));
    }
    panel.appendChild(actions);

    shieldRefs = {
      key: m.structKey,
      statusEl: statusEl,
      blockedPageEl: blockedPageEl,
      blockedTotalEl: blockedTotalEl,
      blockedNetEl: blockedNetEl,
      blockedCosEl: blockedCosEl,
      toggles: toggles,
    };
  }

  function patchShield(content) {
    if (typeof content.width === "number" && content.width > 0 && content.width !== width) return false;
    var m = shieldModel(content);
    if (!shieldRefs || shieldRefs.key !== m.structKey) return false;
    var nextStatus = shieldStatusText(m);
    if (shieldRefs.statusEl.textContent !== nextStatus) shieldRefs.statusEl.textContent = nextStatus;
    if (shieldRefs.blockedPageEl && shieldRefs.blockedTotalEl) {
      var pageText = MB.plural("overlay.shieldBlocked", content.blockedPage || 0);
      var totalText = MB.t("overlay.shieldSession", { count: content.blockedTotal || 0 });
      if (shieldRefs.blockedPageEl.textContent !== pageText) shieldRefs.blockedPageEl.textContent = pageText;
      if (shieldRefs.blockedTotalEl.textContent !== totalText) shieldRefs.blockedTotalEl.textContent = totalText;
    }
    if (shieldRefs.blockedNetEl) {
      var netText = String(content.blockedNetwork || 0);
      if (shieldRefs.blockedNetEl.textContent !== netText) shieldRefs.blockedNetEl.textContent = netText;
    }
    if (shieldRefs.blockedCosEl) {
      var cosText = String(content.blockedCosmetic || 0);
      if (shieldRefs.blockedCosEl.textContent !== cosText) shieldRefs.blockedCosEl.textContent = cosText;
    }
    for (var i = 0; i < shieldRefs.toggles.length; i++) {
      var t = shieldRefs.toggles[i];
      var checked = !!m.exc[t.field];
      if (t.input.checked !== checked) t.input.checked = checked;
    }
    current = content;
    return true;
  }

  // ------------------------------------------------------------------
  // Downloads popover
  // ------------------------------------------------------------------

  function downloadsStructureKey(items) {
    if (!items.length) return "empty";
    return items.map(function (it) { return String(it.id) + ":" + String(it.state); }).join("|");
  }

  function renderDownloads(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    panel.appendChild(el("h2", "panel-title", MB.t("overlay.downloadsTitle")));

    var rows = [];
    if (!items.length) {
      panel.appendChild(el("p", "empty", MB.t("overlay.downloadsEmpty")));
    } else {
      var list = el("div", "dl-list");
      items.forEach(function (item) {
        var r = downloadRow(item);
        rows.push(r);
        list.appendChild(r.node);
      });
      panel.appendChild(list);
    }

    var actions = el("div", "panel-actions");
    actions.appendChild(button("btn ghost", MB.t("overlay.downloadsAll"), function () {
      MB.send({ cmd: "openPage", page: "downloads" });
      close();
    }));
    panel.appendChild(actions);

    dlRefs = {
      key: downloadsStructureKey(items),
      rows: rows,
    };
  }

  function patchDownloads(content) {
    if (typeof content.width === "number" && content.width > 0 && content.width !== width) return false;
    var items = Array.isArray(content.items) ? content.items : [];
    var key = downloadsStructureKey(items);
    if (!dlRefs || dlRefs.key !== key) return false;
    for (var i = 0; i < items.length; i++) {
      var item = items[i];
      var r = dlRefs.rows[i];
      if (!r) return false;
      var name = item.fileName || "";
      if (r.nameEl.textContent !== name) r.nameEl.textContent = name;
      var statusText = L.downloadStatus(item);
      if (r.statusEl.textContent !== statusText) r.statusEl.textContent = statusText;
      if (r.barEl && r.fillEl) {
        var fraction = L.downloadFraction(item);
        r.barEl.classList.toggle("unknown", fraction === null);
        r.fillEl.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      }
    }
    current = content;
    return true;
  }

  function downloadRow(item) {
    var row = el("div", "dl");
    row.appendChild(icon("file"));
    var body = el("div", "body");
    var nameEl = el("span", "name", item.fileName || "");
    body.appendChild(nameEl);
    var barEl = null;
    var fillEl = null;
    if (item.state === "inProgress") {
      barEl = el("div", "bar");
      fillEl = el("span");
      var fraction = L.downloadFraction(item);
      if (fraction === null) barEl.classList.add("unknown");
      fillEl.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      barEl.appendChild(fillEl);
      body.appendChild(barEl);
    }
    var statusEl = el("span", "status", L.downloadStatus(item));
    if (item.state === "failed") statusEl.classList.add("failed");
    body.appendChild(statusEl);
    row.appendChild(body);

    if (item.state === "completed") {
      var actions = el("div", "actions");
      actions.appendChild(iconButton("file", "overlay.open", function () {
        MB.send({ cmd: "openDownload", id: item.id });
        close();
      }));
      actions.appendChild(iconButton("folder", "overlay.showInFolder", function () {
        MB.send({ cmd: "showDownload", id: item.id });
        close();
      }));
      row.appendChild(actions);
      row.addEventListener("dblclick", function () {
        MB.send({ cmd: "openDownload", id: item.id });
        close();
      });
    }
    return { node: row, nameEl: nameEl, statusEl: statusEl, barEl: barEl, fillEl: fillEl };
  }

  // ------------------------------------------------------------------
  // Tab Search popover
  // ------------------------------------------------------------------

  function buildTabIcon(item) {
    var wrap = el("span", "ts-icon");
    if (MB.isInternal(item.url)) {
      wrap.classList.add("internal");
      wrap.appendChild(icon("diamond"));
      return wrap;
    }
    var letter = MB.monogram(item.title, item.url);
    wrap.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(item.url) || letter)));
    wrap.appendChild(el("span", "ts-mono", letter));
    if (item.favicon && MB.isInternal(item.favicon)) {
      wrap.classList.add("has-img");
      var img = new Image();
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("load", function () {
        img.classList.add("loaded");
        wrap.classList.add("img-ok");
      });
      img.addEventListener("error", function () {
        wrap.classList.remove("has-img");
        img.remove();
      });
      img.src = item.favicon;
      wrap.appendChild(img);
    }
    return wrap;
  }

  function renderTabSearchResults(content) {
    if (!tsRefs) return;
    var container = tsRefs.results;
    container.textContent = "";
    var entries = [];
    var open = Array.isArray(content.open) ? content.open : [];
    var closed = Array.isArray(content.closed) ? content.closed : [];

    if (!open.length && !closed.length) {
      container.appendChild(el("p", "empty", MB.t("overlay.tabSearchEmpty")));
      tsRefs.items = entries;
      tsRefs.selected = -1;
      return;
    }

    if (open.length) {
      var openSection = el("div", "ts-section");
      var openHead = el("div", "ts-section-head");
      openHead.appendChild(el("span", "ov-section-title", MB.t("overlay.tabSearchOpen")));
      openHead.appendChild(el("span", "ts-section-count", String(open.length)));
      openSection.appendChild(openHead);

      open.forEach(function (tab) {
        var row = el("div", "ts-row");
        row.setAttribute("role", "option");
        if (tab.active) row.classList.add("active");
        if (tab.sleeping) row.classList.add("sleeping");

        row.appendChild(buildTabIcon(tab));

        var body = el("div", "ts-body");
        var top = el("div", "ts-top");
        if (tab.active) top.appendChild(el("span", "ts-active-dot"));

        var titleText = tab.title || displayUrl(tab.url) || MB.t("chrome.untitled");
        top.appendChild(el("span", "ts-title", titleText));

        if (tab.groupName || tab.groupColor) {
          var pill = el("span", "ts-group");
          var dot = el("span", "ts-group-dot");
          dot.style.setProperty("--ts-group-color", groupColorVar(tab.groupColor));
          pill.appendChild(dot);
          pill.appendChild(el("span", "ts-group-name", tab.groupName || MB.t("tabs.groupDefaultName")));
          top.appendChild(pill);
        }

        body.appendChild(top);
        var urlText = displayUrl(tab.url);
        if (urlText) body.appendChild(el("span", "ts-url", urlText));
        row.appendChild(body);

        var meta = el("div", "ts-meta");
        if (tab.sleeping) {
          var sleepBadge = el("span", "ts-state-icon");
          sleepBadge.title = MB.t("chrome.sleepingTab");
          sleepBadge.setAttribute("aria-label", sleepBadge.title);
          sleepBadge.appendChild(icon("moon"));
          meta.appendChild(sleepBadge);
        }
        if (tab.muted) {
          var muteBadge = el("span", "ts-state-icon");
          muteBadge.title = MB.t("chrome.muted");
          muteBadge.setAttribute("aria-label", muteBadge.title);
          muteBadge.appendChild(icon("muted"));
          meta.appendChild(muteBadge);
        } else if (tab.playingAudio || tab.audio) {
          var audioBadge = el("span", "ts-state-icon audio");
          audioBadge.title = MB.t("chrome.playingAudio");
          audioBadge.setAttribute("aria-label", audioBadge.title);
          audioBadge.appendChild(icon("audio"));
          meta.appendChild(audioBadge);
        }

        var closeBtn = el("button", "ts-close");
        closeBtn.type = "button";
        closeBtn.tabIndex = -1;
        closeBtn.title = MB.t("chrome.closeTab");
        closeBtn.setAttribute("aria-label", closeBtn.title);
        closeBtn.appendChild(icon("close"));
        closeBtn.addEventListener("mousedown", function (e) {
          e.preventDefault();
          e.stopPropagation();
        });
        closeBtn.addEventListener("click", function (e) {
          e.preventDefault();
          e.stopPropagation();
          MB.send({ cmd: "closeTab", id: tab.id });
        });
        meta.appendChild(closeBtn);
        row.appendChild(meta);

        var idx = entries.length;
        row.dataset.index = String(idx);
        row.addEventListener("click", function (e) {
          if (e.target && e.target.closest && e.target.closest(".ts-close")) return;
          MB.send({ cmd: "activateTab", id: tab.id });
          close();
        });

        openSection.appendChild(row);
        entries.push({ kind: "open", id: tab.id, row: row });
      });

      container.appendChild(openSection);
    }

    if (closed.length) {
      var closedSection = el("div", "ts-section");
      var closedHead = el("div", "ts-section-head");
      closedHead.appendChild(el("span", "ov-section-title", MB.t("overlay.tabSearchClosed")));
      closedHead.appendChild(el("span", "ts-section-count", String(closed.length)));
      closedSection.appendChild(closedHead);

      closed.forEach(function (item) {
        var row = el("div", "ts-row closed");
        row.setAttribute("role", "option");

        var iconWrap = el("span", "ts-icon closed");
        iconWrap.appendChild(icon("clock"));
        row.appendChild(iconWrap);

        var body = el("div", "ts-body");
        var top = el("div", "ts-top");
        var titleText = item.title || displayUrl(item.url) || MB.t("chrome.untitled");
        top.appendChild(el("span", "ts-title", titleText));
        body.appendChild(top);
        var urlText = displayUrl(item.url);
        if (urlText) body.appendChild(el("span", "ts-url", urlText));
        row.appendChild(body);

        var idx = entries.length;
        row.dataset.index = String(idx);
        row.addEventListener("click", function () {
          MB.send({ cmd: "reopenClosedAt", index: item.index });
          close();
        });

        closedSection.appendChild(row);
        entries.push({ kind: "closed", index: item.index, row: row });
      });

      container.appendChild(closedSection);
    }

    tsRefs.items = entries;
    var nextQuery = typeof content.query === "string" ? content.query : "";
    var queryChanged = tsRefs.lastQuery !== nextQuery;
    tsRefs.lastQuery = nextQuery;
    var nextSel = (queryChanged || tsRefs.selected < 0)
      ? 0
      : Math.min(tsRefs.selected, entries.length - 1);
    selectTabSearch(nextSel, false);
  }

  function selectTabSearch(index, scroll) {
    if (!tsRefs) return;
    tsRefs.selected = index;
    for (var i = 0; i < tsRefs.items.length; i++) {
      var isSel = i === index;
      var row = tsRefs.items[i].row;
      row.classList.toggle("selected", isSel);
      row.setAttribute("aria-selected", isSel ? "true" : "false");
      if (isSel && scroll && typeof row.scrollIntoView === "function") {
        row.scrollIntoView({ block: "nearest" });
      }
    }
  }

  function moveTabSearch(delta) {
    if (!tsRefs || !tsRefs.items.length) return;
    var count = tsRefs.items.length;
    var next = tsRefs.selected < 0
      ? (delta > 0 ? 0 : count - 1)
      : (tsRefs.selected + delta + count) % count;
    selectTabSearch(next, true);
  }

  function activateTabSearchSelection() {
    if (!tsRefs || !tsRefs.items.length) return;
    var entry = tsRefs.items[tsRefs.selected >= 0 ? tsRefs.selected : 0];
    if (!entry) return;
    if (entry.kind === "open") {
      MB.send({ cmd: "activateTab", id: entry.id });
      close();
    } else if (entry.kind === "closed") {
      MB.send({ cmd: "reopenClosedAt", index: entry.index });
      close();
    }
  }

  function renderTabSearch(content) {
    var searchBar = el("div", "ts-search");
    searchBar.appendChild(icon("search"));

    var input = el("input", "ts-input");
    input.type = "text";
    input.spellcheck = false;
    input.setAttribute("autocomplete", "off");
    input.placeholder = MB.t("overlay.tabSearchPlaceholder");
    input.setAttribute("aria-label", MB.t("overlay.tabSearchTitle"));
    input.value = typeof content.query === "string" ? content.query : "";
    input.addEventListener("input", function () {
      clearTimeout(tabSearchTimer);
      var q = input.value;
      tabSearchTimer = setTimeout(function () {
        MB.send({ cmd: "searchTabs", query: q });
      }, 60);
    });
    searchBar.appendChild(input);

    var results = el("div", "ts-results");
    results.setAttribute("role", "listbox");

    panel.appendChild(searchBar);
    panel.appendChild(results);

    tsRefs = {
      input: input,
      results: results,
      items: [],
      selected: -1,
      lastQuery: input.value,
    };

    renderTabSearchResults(content);

    setTimeout(function () {
      if (tsRefs && tsRefs.input) tsRefs.input.focus();
    }, 0);
  }

  function patchTabSearch(content, forceReport) {
    if (!tsRefs) return false;
    if (content.appearance) MB.applyAppearance(content.appearance);
    if (typeof content.width === "number" && content.width > 0 && content.width !== width) {
      width = content.width;
      panel.style.width = width + "px";
    }
    // Preserve typed text, caret position and focus while user is typing.
    if (
      document.activeElement !== tsRefs.input &&
      typeof content.query === "string" &&
      tsRefs.input.value !== content.query
    ) {
      tsRefs.input.value = content.query;
    }
    renderTabSearchResults(content);
    current = content;
    if (forceReport) lastHeight = 0;
    report();
    return true;
  }

  // ------------------------------------------------------------------
  // Tab Hover Card
  // ------------------------------------------------------------------

  function renderHoverCard(content) {
    if (content.groupName || content.groupColor) {
      var pill = el("div", "hc-group");
      var dot = el("span", "hc-group-dot");
      dot.style.setProperty("--hc-group-color", groupColorVar(content.groupColor));
      pill.appendChild(dot);
      pill.appendChild(el("span", "hc-group-name", content.groupName || MB.t("tabs.groupDefaultName")));
      panel.appendChild(pill);
    }

    var titleText = content.title || displayUrl(content.url) || MB.t("chrome.untitled");
    panel.appendChild(el("div", "hc-title", titleText));

    var urlText = displayUrl(content.url);
    if (urlText) {
      panel.appendChild(el("div", "hc-url", urlText));
    }

    var isSleeping = content.state === "sleeping" || !!content.sleeping;
    var isActive = content.state === "active" || !!content.active;
    var hasMemory = typeof content.memoryMb === "number" && isFinite(content.memoryMb);

    var statusText;
    var dotClass = "hc-status-dot";
    if (isSleeping) {
      statusText = MB.t("overlay.hoverSleeping");
      dotClass += " is-sleeping";
    } else if (hasMemory) {
      statusText = MB.t("overlay.hoverMemory", { mb: Math.round(content.memoryMb) });
      dotClass += isActive ? " is-active" : " is-bg";
    } else if (isActive) {
      statusText = MB.t("overlay.hoverActive");
      dotClass += " is-active";
    } else {
      statusText = MB.t("overlay.hoverBackground");
      dotClass += " is-bg";
    }

    var footer = el("div", "hc-footer");
    footer.appendChild(el("span", dotClass));
    footer.appendChild(el("span", "hc-status-text", statusText));

    if (content.muted) {
      var muteWrap = el("span", "hc-audio-icon");
      muteWrap.appendChild(icon("muted"));
      footer.appendChild(muteWrap);
    } else if (content.audio || content.playingAudio) {
      var audioWrap = el("span", "hc-audio-icon");
      audioWrap.appendChild(icon("audio"));
      footer.appendChild(audioWrap);
    }

    panel.appendChild(footer);
  }

  // ------------------------------------------------------------------
  // Rendering
  // ------------------------------------------------------------------

  function render(content) {
    clearTimeout(findTimer);
    findTimer = null;
    clearTimeout(tabSearchTimer);
    tabSearchTimer = null;

    var prevPanel = (!panel.hidden && current) ? current.panel : null;
    var shouldAnimate = !prevPanel || prevPanel !== content.panel;

    current = content;
    if (content.appearance) MB.applyAppearance(content.appearance);
    var panelWidth = width;
    if (typeof content.width === "number" && content.width > 0) {
      width = content.width;
      panelWidth = width;
    } else if (content.panel === "hoverCard") {
      panelWidth = 260;
    }
    panel.style.width = panelWidth + "px";
    panel.textContent = "";
    panel.dataset.panel = content.panel || "";
    delete panel.dataset.state;
    findInput = null;
    findCount = null;
    shieldRefs = null;
    dlRefs = null;
    tsRefs = null;

    switch (content.panel) {
      case "suggestions": renderSuggestions(content); break;
      case "find": renderFind(content); break;
      case "bookmark": renderBookmark(content); break;
      case "shield": renderShield(content); break;
      case "downloads": renderDownloads(content); break;
      case "tabSearch": renderTabSearch(content); break;
      case "hoverCard": renderHoverCard(content); break;
      default: return;
    }
    panel.hidden = false;
    if (shouldAnimate) triggerPopEnter();
    lastHeight = 0;
    report();
  }

  // The view gets the keyboard only once it is on screen: put the caret back
  // in the panel's field when that happens.
  function refocus() {
    if (!current || document.hidden) return;
    if (current.panel === "find") {
      focusFind();
    } else if (current.panel === "bookmark") {
      var input = panel.querySelector("input");
      if (input && document.activeElement !== input) {
        input.focus();
        input.select();
      }
    } else if (current.panel === "tabSearch" && tsRefs && tsRefs.input) {
      if (document.activeElement !== tsRefs.input) {
        tsRefs.input.focus();
      }
    }
  }
  window.addEventListener("focus", refocus);
  document.addEventListener("visibilitychange", refocus);

  // Popovers close when they lose focus (a click anywhere else).
  window.addEventListener("blur", function () {
    if (!current) return;
    var p = current.panel;
    if (p === "bookmark" || p === "shield" || p === "downloads" || p === "tabSearch") {
      if (p === "bookmark") {
        var input = panel.querySelector("input");
        if (input) MB.send({ cmd: "saveBookmark", title: input.value });
      }
      current = null;
      MB.send({ cmd: "closeOverlay" }); // the click elsewhere already moved focus
    }
  });

  window.addEventListener("keydown", function (e) {
    if (current && current.panel === "tabSearch" && !e.ctrlKey && !e.metaKey && !e.altKey) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        moveTabSearch(1);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        moveTabSearch(-1);
        return;
      }
      if (e.key === "Enter") {
        if (!(e.target && e.target.closest && e.target.closest(".ts-close"))) {
          e.preventDefault();
          activateTabSearchSelection();
          return;
        }
      }
    }

    var action = mbResolveShortcut(e, MB.isMac);
    if (!action) return;
    if (action === "escape") {
      e.preventDefault();
      if (current && current.panel === "find") MB.send({ cmd: "findClose" });
      else close();
      return;
    }
    if (action === "find" && current && current.panel === "find") {
      e.preventDefault();
      focusFind();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    MB.send({ cmd: "shortcut", action: action });
  }, true);

  document.addEventListener("contextmenu", function (e) {
    if (e.target.tagName !== "INPUT" || e.target.type === "checkbox") e.preventDefault();
  });

  window.ov = {
    show: function (content) {
      if (!content || typeof content !== "object") return;
      if (
        content.panel === "tabSearch" &&
        current &&
        current.panel === "tabSearch" &&
        patchTabSearch(content, true)
      ) {
        return;
      }
      render(content);
    },
    // Fresh data for the panel on screen (keeps focus and typed text).
    update: function (content) {
      if (!content || !current || content.panel !== current.panel) return;
      if (content.appearance) MB.applyAppearance(content.appearance);
      if (content.panel === "bookmark") return; // never overwrite typing
      if (content.panel === "shield" && patchShield(content)) return;
      if (content.panel === "downloads" && patchDownloads(content)) return;
      if (content.panel === "tabSearch" && patchTabSearch(content, false)) return;
      render(content);
    },
    hide: function () {
      clearTimeout(findTimer);
      findTimer = null;
      clearTimeout(tabSearchTimer);
      tabSearchTimer = null;
      current = null;
      panel.classList.remove("mb-pop-enter");
      panel.hidden = true;
      panel.textContent = "";
      findInput = null;
      findCount = null;
      shieldRefs = null;
      dlRefs = null;
      tsRefs = null;
      selected = -1;
      lastHeight = 0;
    },
    setLocale: function (strings, meta) {
      MB.setLocale(strings, meta);
      if (!current) return;
      var tsCursor = null;
      if (current.panel === "find" && findInput) {
        current = Object.assign({}, current, { text: findInput.value });
      } else if (current.panel === "bookmark") {
        var inp = panel.querySelector("input");
        if (inp) current = Object.assign({}, current, { title: inp.value });
      } else if (current.panel === "tabSearch" && tsRefs && tsRefs.input) {
        tsCursor = {
          focused: document.activeElement === tsRefs.input,
          start: tsRefs.input.selectionStart,
          end: tsRefs.input.selectionEnd,
        };
        current = Object.assign({}, current, { query: tsRefs.input.value });
      }
      render(current);
      if (tsCursor && tsRefs && tsRefs.input && tsCursor.focused) {
        tsRefs.input.focus();
        if (typeof tsCursor.start === "number" && typeof tsCursor.end === "number") {
          tsRefs.input.setSelectionRange(tsCursor.start, tsCursor.end);
        }
      }
    },
    select: function (index) {
      if (current && current.panel === "suggestions") select(Number(index));
    },
    findResult: function (r) {
      if (!r) return;
      setFindCount(Number(r.total) || 0, Number(r.current) || 0);
    },
  };

  MB.send({ cmd: "overlayReady" });
})();
