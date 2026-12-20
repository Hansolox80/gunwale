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
  // Blocker popover
  // ------------------------------------------------------------------

  function renderShield(content) {
    var state = !content.enabled ? "off" : content.paused ? "paused" : "on";
    panel.dataset.state = state;
    var host = content.host || "";

    var head = el("div", "panel-head");
    head.appendChild(icon("shield"));
    head.appendChild(el("h2", "panel-title", MB.t("overlay.shieldTitle")));
    panel.appendChild(head);

    var status = state === "off"
      ? MB.t("overlay.shieldOff")
      : MB.t(state === "paused" ? "overlay.shieldPaused" : "overlay.shieldOn", { host: host });
    panel.appendChild(el("p", "panel-text", status));

    if (state === "on") {
      var stat = el("div", "shield-stat");
      stat.appendChild(el("strong", "", MB.plural("overlay.shieldBlocked", content.blockedPage || 0)));
      stat.appendChild(el("span", "", MB.t("overlay.shieldSession", { count: content.blockedTotal || 0 })));
      panel.appendChild(stat);
    }

    var actions = el("div", "panel-actions");
    actions.appendChild(button("btn ghost", MB.t("overlay.shieldSettings"), function () {
      MB.send({ cmd: "openPage", page: "settings" });
      close();
    }));
    actions.appendChild(el("span", "spacer"));
    if (state !== "off" && host) {
      var paused = state === "paused";
      actions.appendChild(button(paused ? "btn primary" : "btn", MB.t(paused ? "overlay.shieldResume" : "overlay.shieldPause"),
        function () { MB.send({ cmd: "setSitePaused", paused: !paused }); }));
    }
    panel.appendChild(actions);
  }

  // ------------------------------------------------------------------
  // Downloads popover
  // ------------------------------------------------------------------

  function renderDownloads(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    panel.appendChild(el("h2", "panel-title", MB.t("overlay.downloadsTitle")));

    if (!items.length) {
      panel.appendChild(el("p", "empty", MB.t("overlay.downloadsEmpty")));
    } else {
      var list = el("div", "dl-list");
      items.forEach(function (item) { list.appendChild(downloadRow(item)); });
      panel.appendChild(list);
    }

    var actions = el("div", "panel-actions");
    actions.appendChild(button("btn ghost", MB.t("overlay.downloadsAll"), function () {
      MB.send({ cmd: "openPage", page: "downloads" });
      close();
    }));
    panel.appendChild(actions);
  }

  function downloadRow(item) {
    var row = el("div", "dl");
    row.appendChild(icon("file"));
    var body = el("div", "body");
    body.appendChild(el("span", "name", item.fileName || ""));
    if (item.state === "inProgress") {
      var bar = el("div", "bar");
      var fill = el("span");
      var fraction = L.downloadFraction(item);
      if (fraction === null) bar.classList.add("unknown");
      fill.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      bar.appendChild(fill);
      body.appendChild(bar);
    }
    var status = el("span", "status", L.downloadStatus(item));
    if (item.state === "failed") status.classList.add("failed");
    body.appendChild(status);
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
    return row;
  }

  // ------------------------------------------------------------------
  // Rendering
  // ------------------------------------------------------------------

  function render(content) {
    current = content;
    if (typeof content.width === "number" && content.width > 0) width = content.width;
    panel.style.width = width + "px";
    panel.textContent = "";
    panel.dataset.panel = content.panel || "";
    delete panel.dataset.state;
    findInput = null;
    findCount = null;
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
      var input = panel.querySelector("input");
      if (p === "bookmark" && input) MB.send({ cmd: "saveBookmark", title: input.value });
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
    if (e.target.tagName !== "INPUT") e.preventDefault();
  });

  window.ov = {
    show: function (content) {
      if (content && typeof content === "object") render(content);
    },
    // Fresh data for the panel on screen (keeps focus and typed text).
    update: function (content) {
      if (!content || !current || content.panel !== current.panel) return;
      if (content.panel === "bookmark") return; // never overwrite typing
      render(content);
    },
    hide: function () {
      current = null;
      panel.hidden = true;
      panel.textContent = "";
      findInput = null;
      findCount = null;
      selected = -1;
      lastHeight = 0;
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
