// The overlay view: one small privileged page that renders whichever panel
// Rust asks for (address bar suggestions, find bar, bookmark / blocker /
// downloads popovers). Rust pushes content with window.ov.show(); the page
// lays it out at the given width and reports its height, and only then is
// the view placed and shown.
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
  var lastHeight = 0;
  var shieldRefs = null;
  var dlRefs = null;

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
    // getBoundingClientRect forces layout, so this also works while the
    // view is still hidden (no animation frames run there).
    var h = Math.ceil(panel.getBoundingClientRect().height);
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

  function setFindCount(total, current) {
    if (!findCount) return;
    var hasText = findInput && findInput.value.length > 0;
    if (!hasText) {
      findCount.textContent = "";
      findCount.classList.remove("none");
    } else if (total === 0) {
      findCount.textContent = MB.t("overlay.findNone");
      findCount.classList.add("none");
    } else {
      findCount.textContent = MB.t("overlay.findCount", { current: current, total: total });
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
    if (m.state === "on") {
      var stat = el("div", "shield-stat");
      blockedPageEl = el("strong", "", MB.plural("overlay.shieldBlocked", content.blockedPage || 0));
      blockedTotalEl = el("span", "", MB.t("overlay.shieldSession", { count: content.blockedTotal || 0 }));
      stat.appendChild(blockedPageEl);
      stat.appendChild(blockedTotalEl);
      panel.appendChild(stat);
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
  // Rendering
  // ------------------------------------------------------------------

  function render(content) {
    clearTimeout(findTimer);
    findTimer = null;
    current = content;
    if (content.appearance) MB.applyAppearance(content.appearance);
    if (typeof content.width === "number" && content.width > 0) width = content.width;
    panel.style.width = width + "px";
    panel.textContent = "";
    panel.dataset.panel = content.panel || "";
    delete panel.dataset.state;
    findInput = null;
    findCount = null;
    shieldRefs = null;
    dlRefs = null;
    switch (content.panel) {
      case "suggestions": renderSuggestions(content); break;
      case "find": renderFind(content); break;
      case "bookmark": renderBookmark(content); break;
      case "shield": renderShield(content); break;
      case "downloads": renderDownloads(content); break;
      default: return;
    }
    panel.hidden = false;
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
    }
  }
  window.addEventListener("focus", refocus);
  document.addEventListener("visibilitychange", refocus);

  // Popovers close when they lose focus (a click anywhere else).
  window.addEventListener("blur", function () {
    if (!current) return;
    var p = current.panel;
    if (p === "bookmark" || p === "shield" || p === "downloads") {
      if (p === "bookmark") {
        var input = panel.querySelector("input");
        if (input) MB.send({ cmd: "saveBookmark", title: input.value });
      }
      current = null;
      MB.send({ cmd: "closeOverlay" }); // the click elsewhere already moved focus
    }
  });

  window.addEventListener("keydown", function (e) {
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
      if (content && typeof content === "object") render(content);
    },
    // Fresh data for the panel on screen (keeps focus and typed text).
    update: function (content) {
      if (!content || !current || content.panel !== current.panel) return;
      if (content.appearance) MB.applyAppearance(content.appearance);
      if (content.panel === "bookmark") return; // never overwrite typing
      if (content.panel === "shield" && patchShield(content)) return;
      if (content.panel === "downloads" && patchDownloads(content)) return;
      render(content);
    },
    hide: function () {
      clearTimeout(findTimer);
      findTimer = null;
      current = null;
      panel.hidden = true;
      panel.textContent = "";
      findInput = null;
      findCount = null;
      shieldRefs = null;
      dlRefs = null;
      selected = -1;
      lastHeight = 0;
    },
    setLocale: function (strings, meta) {
      MB.setLocale(strings, meta);
      if (!current) return;
      if (current.panel === "find" && findInput) {
        current = Object.assign({}, current, { text: findInput.value });
      } else if (current.panel === "bookmark") {
        var inp = panel.querySelector("input");
        if (inp) current = Object.assign({}, current, { title: inp.value });
      }
      render(current);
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
