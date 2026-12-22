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
  var openedAt = 0; // timestamp of panel open (guards WebView2 focus-handoff blur race)
  var width = 320;
  var selected = -1; // highlighted suggestion
  var findTimer = null;
  var tabSearchTimer = null;
  var lastHeight = 0;
  var shieldRefs = null;
  var dlRefs = null;
  var dlToastTimer = null;
  var dlToastHideTimer = null;
  var dlSessionUi = { searchOpen: false, searchQuery: "", menuOpen: false };
  var tsRefs = null;
  var ctxRefs = null;
  var pwRefs = null;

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

  var SVG_NS = "http://www.w3.org/2000/svg";

  var CTX_ICONS = {
    plus: [{ t: "path", d: "M8 3.2v9.6M3.2 8h9.6" }],
    folder: [{ t: "path", d: "M2.3 4.3h4l1.3 1.4h6.1v6.8h-11.4Z" }],
    split: [
      { t: "rect", x: "2.2", y: "3", width: "11.6", height: "10", rx: "1.5" },
      { t: "path", d: "M8 3v10" },
    ],
    reload: [
      { t: "path", d: "M12.8 6.2A5 5 0 1 0 13 9" },
      { t: "path", d: "M13 3v3.4H9.6" },
    ],
    volume: [
      { t: "path", d: "M2.8 6.2h2.3L8.4 3.5v9L5.1 9.8H2.8Z" },
      { t: "path", d: "M10.7 5.6a3.4 3.4 0 0 1 0 4.8" },
      { t: "path", d: "M12.5 4a5.6 5.6 0 0 1 0 8" },
    ],
    volumeOff: [
      { t: "path", d: "M2.8 6.2h2.3L8.4 3.5v9L5.1 9.8H2.8Z" },
      { t: "path", d: "m10.5 6.3 3.2 3.4m0-3.4-3.2 3.4" },
    ],
    pin: [
      { t: "path", d: "M5.5 2.8h5l-.8 3.7 1.8 1.8v1.2H4.5V8.3l1.8-1.8Z" },
      { t: "path", d: "M8 9.5v4.2" },
    ],
    moon: [{ t: "path", d: "M13 9.6A5.5 5.5 0 0 1 6.4 3a5.5 5.5 0 1 0 6.6 6.6Z" }],
    copy: [
      { t: "rect", x: "5.5", y: "5.5", width: "7.5", height: "8", rx: "1.2" },
      { t: "path", d: "M3.8 10.5H3.2A1.2 1.2 0 0 1 2 9.3V3.2A1.2 1.2 0 0 1 3.2 2h5.6A1.2 1.2 0 0 1 10 3.2v.6" },
    ],
    star: [{ t: "path", d: "m8 2.4 1.6 3.3 3.7.5-2.7 2.5.7 3.7L8 10.6l-3.3 1.8.7-3.7-2.7-2.5 3.7-.5Z" }],
    link: [
      { t: "path", d: "M6.6 9.4 9.4 6.6" },
      { t: "path", d: "M8.8 5.2 10.2 3.8a2.3 2.3 0 1 1 3.2 3.2L12 8.4" },
      { t: "path", d: "M7.2 10.8 5.8 12.2a2.3 2.3 0 1 1-3.2-3.2L4 7.6" },
    ],
    close: [{ t: "path", d: "m4.3 4.3 7.4 7.4M11.7 4.3l-7.4 7.4" }],
    undo: [
      { t: "path", d: "M3.2 6.2h6.3a3.5 3.5 0 1 1 0 7H6.5" },
      { t: "path", d: "M5.6 3.7 3 6.2l2.6 2.5" },
    ],
    back: [{ t: "path", d: "M10 3.5 5.5 8l4.5 4.5" }],
    forward: [{ t: "path", d: "m6 3.5 4.5 4.5L6 12.5" }],
    save: [
      { t: "path", d: "M3 3h8l2 2v8H3Z" },
      { t: "path", d: "M5.5 3v3.5h5V3" },
      { t: "path", d: "M5.5 13v-3.5h5V13" },
    ],
    print: [
      { t: "path", d: "M4.5 6V2.8h7V6" },
      { t: "rect", x: "2.5", y: "6", width: "11", height: "5", rx: "1.2" },
      { t: "path", d: "M4.5 9.5h7v3.7h-7Z" },
    ],
    code: [
      { t: "path", d: "M5.5 4.5 2.3 8l3.2 3.5" },
      { t: "path", d: "M10.5 4.5 13.7 8l-3.2 3.5" },
      { t: "path", d: "M9.2 3.2 6.8 12.8" },
    ],
    inspect: [
      { t: "rect", x: "2.3", y: "2.8", width: "11.4", height: "9.2", rx: "1.4" },
      { t: "path", d: "M8.6 8.2 13.5 10l-2 .9-.9 2Z" },
    ],
    search: [
      { t: "circle", cx: "7", cy: "7", r: "4.25" },
      { t: "path", d: "m10.2 10.2 3.3 3.3" },
    ],
    cut: [
      { t: "circle", cx: "4.5", cy: "11.5", r: "1.8" },
      { t: "circle", cx: "11.5", cy: "11.5", r: "1.8" },
      { t: "path", d: "M5.8 10.2 11.8 3.2" },
      { t: "path", d: "M10.2 10.2 4.2 3.2" },
    ],
    paste: [
      { t: "rect", x: "4", y: "3.5", width: "8", height: "10", rx: "1.3" },
      { t: "path", d: "M6 3.5V2.5h4v1" },
      { t: "path", d: "M6 7.5h4M6 10.2h3" },
    ],
    selectAll: [
      { t: "path", d: "M2.5 5V3.2A.7.7 0 0 1 3.2 2.5H5M11 2.5h1.8a.7.7 0 0 1 .7.7V5M13.5 11v1.8a.7.7 0 0 1-.7.7H11M5 13.5H3.2a.7.7 0 0 1-.7-.7V11" },
      { t: "rect", x: "5.5", y: "5.5", width: "5", height: "5", rx: "0.6" },
    ],
    image: [
      { t: "rect", x: "2.3", y: "3", width: "11.4", height: "10", rx: "1.4" },
      { t: "circle", cx: "5.5", cy: "6.2", r: "1" },
      { t: "path", d: "M3.2 11.5 6.4 8.4l2.2 2.1 2-2 2.2 3" },
    ],
    shield: [{ t: "path", d: "M8 2.3 3.2 4v3.6c0 3 2 5.1 4.8 6.1 2.8-1 4.8-3.1 4.8-6.1V4Z" }],
    chart: [
      { t: "path", d: "M3 13h10" },
      { t: "path", d: "M4.8 13V8.5" },
      { t: "path", d: "M8 13V5" },
      { t: "path", d: "M11.2 13V6.8" },
    ],
    settings: [
      { t: "circle", cx: "8", cy: "8", r: "2.2" },
      { t: "path", d: "M8 2.2v1.6M8 12.2v1.6M2.2 8h1.6M12.2 8h1.6M3.9 3.9l1.1 1.1M11 11l1.1 1.1M12.1 3.9 11 5M5 11l-1.1 1.1" },
    ],
    palette: [
      { t: "path", d: "M8 2.5a5.5 5.5 0 1 0 0 11h.8a1.5 1.5 0 0 0 1.2-2.4 1.3 1.3 0 0 1 1-2.1h1.2A1.8 1.8 0 0 0 13.5 7.2 5.5 5.5 0 0 0 8 2.5Z" },
      { t: "circle", cx: "5.5", cy: "6.6", r: "0.7" },
      { t: "circle", cx: "8", cy: "5.2", r: "0.7" },
      { t: "circle", cx: "10.5", cy: "6.4", r: "0.7" },
    ],
    edit: [
      { t: "path", d: "M10.8 2.8 13.2 5.2 5.6 12.8H3.2v-2.4Z" },
      { t: "path", d: "M9.4 4.2 11.8 6.6" },
    ],
    trash: [
      { t: "path", d: "M3.2 4.5h9.6" },
      { t: "path", d: "M6 4.5V3h4v1.5" },
      { t: "path", d: "M4.5 4.5l.6 8.5h5.8l.6-8.5" },
    ],
    private: [
      { t: "path", d: "M2 7.5h12M4.3 7.5 5.4 3.5h5.2l1.1 4M7.2 11.2h1.6" },
      { t: "circle", cx: "5.2", cy: "11.2", r: "1.9" },
      { t: "circle", cx: "10.8", cy: "11.2", r: "1.9" },
    ],
    key: [
      { t: "circle", cx: "5.4", cy: "8", r: "2.6" },
      { t: "path", d: "M8 8h5.5M11.5 8v2.2M13.5 8v1.6" },
    ],
    eye: [
      { t: "path", d: "M1.8 8s2.4-4 6.2-4 6.2 4 6.2 4-2.4 4-6.2 4-6.2-4-6.2-4Z" },
      { t: "circle", cx: "8", cy: "8", r: "1.8" },
    ],
    eyeOff: [
      { t: "path", d: "M2.5 2.5l11 11" },
      { t: "path", d: "M6.5 4.2A6.5 6.5 0 0 1 8 4c3.8 0 6.2 4 6.2 4a10.4 10.4 0 0 1-2 2.4" },
      { t: "path", d: "M4.2 5.4A10 10 0 0 0 1.8 8s2.4 4 6.2 4c1 0 1.9-.3 2.7-.7" },
    ],
    user: [
      { t: "circle", cx: "8", cy: "5.4", r: "2.4" },
      { t: "path", d: "M3.2 13.2a4.8 4.8 0 0 1 9.6 0" },
    ],
    chevronRight: [{ t: "path", d: "m6.2 4 4 4-4 4" }],
    pause: [{ t: "path", d: "M5.5 3.5v9M10.5 3.5v9" }],
    play: [{ t: "path", d: "M5.2 3.6 12.2 8 5.2 12.4Z" }],
    check: [{ t: "path", d: "M3.2 8.2 6.5 11.5 12.8 4.8" }],
    more: [
      { t: "circle", cx: "3.5", cy: "8", r: "1.15", fill: "currentColor", stroke: "none" },
      { t: "circle", cx: "8", cy: "8", r: "1.15", fill: "currentColor", stroke: "none" },
      { t: "circle", cx: "12.5", cy: "8", r: "1.15", fill: "currentColor", stroke: "none" },
    ],
    retry: [
      { t: "path", d: "M13 8a5 5 0 1 1-1.6-3.7" },
      { t: "path", d: "M12.2 2v2.9H9.3" },
    ],
    externalLink: [
      { t: "path", d: "M11.6 9.2v2.6a1.2 1.2 0 0 1-1.2 1.2H4.2A1.2 1.2 0 0 1 3 11.8V5.6a1.2 1.2 0 0 1 1.2-1.2h2.6" },
      { t: "path", d: "M9.5 3H13v3.5" },
      { t: "path", d: "M7 9l6-6" },
    ],
  };

  function makeSvgIcon(name) {
    var spec = CTX_ICONS[name];
    var svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", "icon");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.5");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    svg.setAttribute("aria-hidden", "true");
    if (spec) {
      for (var i = 0; i < spec.length; i++) {
        var def = spec[i];
        var node = document.createElementNS(SVG_NS, def.t);
        for (var k in def) {
          if (k !== "t" && Object.prototype.hasOwnProperty.call(def, k)) {
            node.setAttribute(k, def[k]);
          }
        }
        svg.appendChild(node);
      }
    }
    return svg;
  }

  function icon(name) {
    var node = icons.querySelector('[data-icon="' + name + '"]');
    if (node) return node.cloneNode(true);
    if (CTX_ICONS[name]) return makeSvgIcon(name);
    return el("span");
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
    if (current.panel === "downloads") {
      h = Math.ceil((panel.offsetHeight || panel.getBoundingClientRect().height) + 10);
    } else if (current.panel === "contextMenu" && ctxRefs && ctxRefs.openSub && !ctxRefs.openSub.classList.contains("is-inline")) {
      var subBottom = Math.ceil(ctxRefs.openSub.offsetTop + ctxRefs.openSub.offsetHeight + 6);
      if (subBottom > h) h = subBottom;
    }
    if (h > 0 && h !== lastHeight) {
      lastHeight = h;
      MB.send({ cmd: "overlaySize", height: h });
    }
  }

  var reportSize = report;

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
      activeProtections.push({ id: "fp", key: "overlay.shieldTagFingerprint" });
    }
    if (prot.blockWebgl && !exc.allowWebgl) {
      activeProtections.push({ id: "webgl", key: "overlay.shieldTagWebgl" });
    }
    if (prot.httpsOnly && !exc.allowHttp) {
      activeProtections.push({ id: "https", key: "overlay.shieldTagHttps" });
    }
    if (prot.webrtcIpProtection) {
      activeProtections.push({ id: "webrtc", key: "overlay.shieldTagWebrtc" });
    }
    if (prot.stripTrackingParams) {
      activeProtections.push({ id: "strip", key: "overlay.shieldTagStrip" });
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

  function dlIsActive(state) {
    return state === "inProgress" || state === "paused";
  }

  function dlTr(key, vars, fallback) {
    var s = MB.t(key, vars);
    return s === key && fallback !== undefined ? fallback : s;
  }

  function dlRound1(n) {
    return n >= 100 ? Math.round(n).toString() : (Math.round(n * 10) / 10).toString();
  }

  function dlFormatBytes(n) {
    var num = Number(n) || 0;
    if (num < 1024) return dlTr("downloads.bytes", { n: num }, num + " B");
    if (num < 1024 * 1024) return dlTr("downloads.kb", { n: dlRound1(num / 1024) }, dlRound1(num / 1024) + " KB");
    if (num < 1024 * 1024 * 1024) return dlTr("downloads.mb", { n: dlRound1(num / (1024 * 1024)) }, dlRound1(num / (1024 * 1024)) + " MB");
    return dlTr("downloads.gb", { n: dlRound1(num / (1024 * 1024 * 1024)) }, dlRound1(num / (1024 * 1024 * 1024)) + " GB");
  }

  function dlFormatSpeed(bps) {
    var n = Number(bps) || 0;
    if (n <= 0) return "";
    if (n < 1024) return dlTr("downloads.speedBps", { n: Math.round(n) }, Math.round(n) + " B/s");
    if (n < 1024 * 1024) return dlTr("downloads.speedKbps", { n: dlRound1(n / 1024) }, dlRound1(n / 1024) + " KB/s");
    return dlTr("downloads.speedMbps", { n: dlRound1(n / (1024 * 1024)) }, dlRound1(n / (1024 * 1024)) + " MB/s");
  }

  function dlFormatEta(secs) {
    var n = Number(secs);
    if (!isFinite(n) || n <= 0) return "";
    if (n < 60) {
      var s = Math.max(1, Math.round(n));
      return dlTr("downloads.etaSeconds", { n: s }, s + "s");
    }
    var m = Math.max(1, Math.ceil(n / 60));
    return dlTr("downloads.etaMinutes", { n: m }, m + "m");
  }

  function dlClearToastTimers() {
    clearTimeout(dlToastTimer);
    dlToastTimer = null;
    clearTimeout(dlToastHideTimer);
    dlToastHideTimer = null;
  }

  function dlShowToast(message) {
    if (!dlRefs || !dlRefs.toastEl || !message) return;
    dlClearToastTimers();
    var toast = dlRefs.toastEl;
    toast.textContent = message;
    toast.hidden = false;
    toast.classList.remove("is-visible");
    void toast.offsetWidth;
    toast.classList.add("is-visible");
    report();
    dlToastTimer = setTimeout(function () {
      dlToastTimer = null;
      if (!dlRefs || !dlRefs.toastEl) return;
      dlRefs.toastEl.classList.remove("is-visible");
      dlToastHideTimer = setTimeout(function () {
        dlToastHideTimer = null;
        if (!dlRefs || !dlRefs.toastEl) return;
        dlRefs.toastEl.hidden = true;
        report();
      }, 170);
    }, 2600);
  }

  function dlMakeFileIcon(state) {
    var wrap = el("span", "dl-file-icon");
    wrap.setAttribute("aria-hidden", "true");
    var svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", "dl-file-svg");
    svg.setAttribute("viewBox", "0 0 32 32");
    var bodyPath = document.createElementNS(SVG_NS, "path");
    bodyPath.setAttribute("d", "M8.5 4.5h9.2l5.8 5.8v16.2a1.5 1.5 0 0 1-1.5 1.5H8.5A1.5 1.5 0 0 1 7 26.5V6a1.5 1.5 0 0 1 1.5-1.5Z");
    var foldPath = document.createElementNS(SVG_NS, "path");
    foldPath.setAttribute("d", "M17.5 4.5v5a1 1 0 0 0 1 1h5");
    svg.appendChild(bodyPath);
    svg.appendChild(foldPath);
    wrap.appendChild(svg);

    var badge = el("span", "dl-state-badge is-" + (state || "inProgress"));
    if (state === "completed") {
      var chkSvg = document.createElementNS(SVG_NS, "svg");
      chkSvg.setAttribute("viewBox", "0 0 10 10");
      var chk = document.createElementNS(SVG_NS, "path");
      chk.setAttribute("d", "M2.1 5.2 4.1 7.2 7.9 3.1");
      chkSvg.appendChild(chk);
      badge.appendChild(chkSvg);
    } else if (state === "cancelled" || state === "failed") {
      var xSvg = document.createElementNS(SVG_NS, "svg");
      xSvg.setAttribute("viewBox", "0 0 10 10");
      var xp = document.createElementNS(SVG_NS, "path");
      xp.setAttribute("d", "M2.6 2.6 7.4 7.4M7.4 2.6 2.6 7.4");
      xSvg.appendChild(xp);
      badge.appendChild(xSvg);
    }
    wrap.appendChild(badge);
    return wrap;
  }

  function dlHeadIconButton(name, titleKey, onClick) {
    var b = el("button", "icon-btn dl-head-btn");
    b.type = "button";
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.appendChild(icon(name));
    b.addEventListener("click", onClick);
    return b;
  }

  function dlRowIconButton(name, titleKey, onClick) {
    var b = el("button", "icon-btn dl-row-btn");
    b.type = "button";
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.appendChild(icon(name));
    b.addEventListener("click", onClick);
    return b;
  }

  function dlProgressText(item) {
    var rec = dlFormatBytes(item.received);
    if (item.total) {
      var tot = dlFormatBytes(item.total);
      return rec + " / " + tot;
    }
    return rec;
  }

  function dlStatusText(item) {
    var sep = " \u2022 ";
    if (item.state === "inProgress") {
      var parts = [];
      var speed = dlFormatSpeed(item.speedBps);
      var eta = dlFormatEta(item.etaSecs);
      if (!speed && !eta) parts.push(dlTr("downloads.stateInProgress", null, "Downloading\u2026"));
      parts.push(dlProgressText(item));
      if (speed) parts.push(speed);
      if (eta) parts.push(eta);
      return parts.join(sep);
    }
    if (item.state === "paused") {
      var pausedLabel = dlTr("overlay.statePaused", null, dlTr("downloads.statePaused", null, "Paused"));
      return pausedLabel + sep + dlProgressText(item);
    }
    if (item.state === "completed") {
      var done = dlTr("downloads.stateCompleted", null, "Done");
      var size = dlFormatBytes(item.total || item.received);
      return done + sep + size;
    }
    if (item.state === "cancelled") {
      var cancelled = dlTr("downloads.stateCancelled", null, "Cancelled");
      var cSize = Number(item.total || item.received) || 0;
      return cSize > 0 ? (cancelled + sep + dlFormatBytes(cSize)) : cancelled;
    }
    if (item.state === "failed") {
      var reason = (typeof item.error === "string" && item.error.trim()) ? item.error.trim() : "";
      if (reason) return dlTr("downloads.failedReason", { reason: reason }, "Failed" + sep + reason);
      return dlTr("downloads.stateFailed", null, "Failed");
    }
    return L.downloadStatus(item);
  }

  function dlUpdateBadge(badgeEl, item) {
    if (!badgeEl) return;
    var segs = Number(item.segments) || 0;
    var show = dlIsActive(item.state) && segs > 1;
    badgeEl.hidden = !show;
    if (show) {
      var text = dlTr("downloads.acceleratedBadge", { n: segs }, segs + "\u00d7");
      if (badgeEl.textContent !== text) badgeEl.textContent = text;
    }
  }

  function downloadsStructureKey(items) {
    if (!items.length) return "empty";
    return items.map(function (it) { return String(it.id) + ":" + String(it.state); }).join("|");
  }

  function dlSetCaret(card, content) {
    var caret = (typeof content.caretRight === "number" && isFinite(content.caretRight))
      ? Math.round(content.caretRight)
      : 20;
    card.style.setProperty("--caret-right", caret + "px");
  }

  function dlApplyFilter() {
    if (!dlRefs) return;
    var q = (dlRefs.searchQuery || "").trim().toLowerCase();
    var visibleCount = 0;
    for (var i = 0; i < dlRefs.rows.length; i++) {
      var r = dlRefs.rows[i];
      var match = !q || r.searchText.indexOf(q) !== -1;
      r.node.hidden = !match;
      if (match) visibleCount++;
    }
    if (dlRefs.searchClearBtn) dlRefs.searchClearBtn.hidden = !dlRefs.searchQuery;
    if (dlRefs.listEl) dlRefs.listEl.hidden = !dlRefs.rows.length || visibleCount === 0;
    if (dlRefs.emptyEl) dlRefs.emptyEl.hidden = visibleCount > 0;
    report();
  }

  function dlSetMenuOpen(open) {
    if (!dlRefs) return;
    dlRefs.menuOpen = !!open;
    dlSessionUi.menuOpen = !!open;
    if (dlRefs.menuEl) dlRefs.menuEl.hidden = !open;
    if (dlRefs.moreBtn) {
      dlRefs.moreBtn.classList.toggle("is-active", !!open);
      dlRefs.moreBtn.setAttribute("aria-expanded", open ? "true" : "false");
    }
    report();
  }

  function dlSetSearchOpen(open, focusInput) {
    if (!dlRefs) return;
    dlRefs.searchOpen = !!open;
    dlSessionUi.searchOpen = !!open;
    if (dlRefs.searchBar) dlRefs.searchBar.hidden = !open;
    if (dlRefs.searchBtn) {
      dlRefs.searchBtn.classList.toggle("is-active", !!open);
      dlRefs.searchBtn.setAttribute("aria-pressed", open ? "true" : "false");
    }
    if (!open) {
      dlRefs.searchQuery = "";
      dlSessionUi.searchQuery = "";
      if (dlRefs.searchInput) dlRefs.searchInput.value = "";
      dlApplyFilter();
    } else if (focusInput && dlRefs.searchInput) {
      setTimeout(function () {
        if (dlRefs && dlRefs.searchInput && dlRefs.searchOpen) dlRefs.searchInput.focus();
      }, 0);
    }
    report();
  }

  function renderDownloads(content, animate) {
    var items = Array.isArray(content.items) ? content.items : [];
    var card = el("div", animate ? "panel dl-panel dl-enter" : "panel dl-panel");
    dlSetCaret(card, content);

    // Header
    var head = el("div", "dl-head");
    var brand = el("div", "dl-head-brand");
    var logo = el("span", "ship-mark dl-logo");
    logo.setAttribute("aria-hidden", "true");
    brand.appendChild(logo);
    brand.appendChild(el("h2", "dl-title", MB.t("overlay.downloadsTitle")));
    head.appendChild(brand);

    var headActions = el("div", "dl-head-actions");
    headActions.appendChild(dlHeadIconButton("folder", "overlay.downloadsOpenFolder", function () {
      MB.send({ cmd: "openDownloadsFolder" });
      close();
    }));

    var searchBtn = dlHeadIconButton("search", "overlay.downloadsSearch", function () {
      if (dlRefs && dlRefs.menuOpen) dlSetMenuOpen(false);
      dlSetSearchOpen(!(dlRefs && dlRefs.searchOpen), true);
    });
    searchBtn.setAttribute("aria-pressed", "false");
    headActions.appendChild(searchBtn);

    var moreBtn = dlHeadIconButton("more", "overlay.downloadsMore", function (e) {
      e.stopPropagation();
      dlSetMenuOpen(!(dlRefs && dlRefs.menuOpen));
    });
    moreBtn.setAttribute("aria-haspopup", "menu");
    moreBtn.setAttribute("aria-expanded", "false");
    headActions.appendChild(moreBtn);

    headActions.appendChild(dlHeadIconButton("close", "overlay.close", close));
    head.appendChild(headActions);
    card.appendChild(head);

    // Inline search bar (toggled by Search button)
    var searchBar = el("div", "dl-search-bar");
    searchBar.hidden = true;
    searchBar.appendChild(icon("search"));
    var searchInput = el("input", "dl-search-input");
    searchInput.type = "text";
    searchInput.spellcheck = false;
    searchInput.setAttribute("autocomplete", "off");
    searchInput.placeholder = MB.t("overlay.downloadsSearchPlaceholder");
    searchInput.setAttribute("aria-label", MB.t("overlay.downloadsSearch"));
    searchInput.addEventListener("input", function () {
      if (!dlRefs) return;
      dlRefs.searchQuery = searchInput.value;
      dlSessionUi.searchQuery = searchInput.value;
      dlApplyFilter();
    });
    searchBar.appendChild(searchInput);

    var searchClearBtn = el("button", "icon-btn dl-search-clear");
    searchClearBtn.type = "button";
    searchClearBtn.hidden = true;
    searchClearBtn.title = MB.t("overlay.close");
    searchClearBtn.setAttribute("aria-label", MB.t("overlay.close"));
    searchClearBtn.appendChild(icon("close"));
    searchClearBtn.addEventListener("click", function () {
      if (!dlRefs) return;
      searchInput.value = "";
      dlRefs.searchQuery = "";
      dlSessionUi.searchQuery = "";
      dlApplyFilter();
      searchInput.focus();
    });
    searchBar.appendChild(searchClearBtn);
    card.appendChild(searchBar);

    // Subtle toast banner (shown for 2.6s when toggling "Will open when done")
    var toastEl = el("div", "dl-toast");
    toastEl.setAttribute("role", "status");
    toastEl.setAttribute("aria-live", "polite");
    toastEl.hidden = true;
    card.appendChild(toastEl);

    // More options dropdown
    var menuEl = el("div", "dl-more-menu");
    menuEl.setAttribute("role", "menu");
    menuEl.hidden = true;

    function menuItem(labelKey, onClick) {
      var btn = el("button", "dl-menu-item", MB.t(labelKey));
      btn.type = "button";
      btn.setAttribute("role", "menuitem");
      btn.addEventListener("click", function (e) {
        e.stopPropagation();
        dlSetMenuOpen(false);
        onClick();
      });
      return btn;
    }

    menuEl.appendChild(menuItem("overlay.downloadsSeeAll", function () {
      MB.send({ cmd: "openPage", page: "downloads" });
      close();
    }));
    menuEl.appendChild(menuItem("overlay.downloadsClearFinished", function () {
      MB.send({ cmd: "clearDownloads" });
    }));
    var pauseAllBtn = menuItem("overlay.downloadsPauseAll", function () {
      MB.send({ cmd: "pauseAllDownloads" });
    });
    pauseAllBtn.disabled = !items.some(function (it) { return it.state === "inProgress"; });
    menuEl.appendChild(pauseAllBtn);
    var sep = el("div", "dl-menu-sep");
    sep.setAttribute("role", "separator");
    menuEl.appendChild(sep);
    menuEl.appendChild(menuItem("overlay.downloadsSettings", function () {
      MB.send({ cmd: "openPage", page: "settings" });
      close();
    }));
    card.appendChild(menuEl);

    // Dismiss dropdown on click elsewhere inside popover
    card.addEventListener("click", function (e) {
      if (!dlRefs || !dlRefs.menuOpen) return;
      if (menuEl.contains(e.target) || moreBtn.contains(e.target)) return;
      dlSetMenuOpen(false);
    });

    // Items list
    var rows = [];
    var listEl = el("div", "dl-list");
    items.forEach(function (item) {
      var r = downloadRow(item);
      rows.push(r);
      listEl.appendChild(r.node);
    });
    card.appendChild(listEl);

    var emptyEl = el("p", "dl-empty", MB.t("overlay.downloadsEmptyRecent"));
    emptyEl.hidden = items.length > 0;
    card.appendChild(emptyEl);

    // Footer
    var foot = el("div", "dl-foot");
    var seeAllBtn = el("button", "dl-see-all");
    seeAllBtn.type = "button";
    seeAllBtn.appendChild(el("span", "", MB.t("overlay.downloadsSeeAll")));
    seeAllBtn.appendChild(icon("externalLink"));
    seeAllBtn.addEventListener("click", function () {
      MB.send({ cmd: "openPage", page: "downloads" });
      close();
    });
    foot.appendChild(seeAllBtn);
    card.appendChild(foot);

    panel.appendChild(card);

    dlRefs = {
      key: downloadsStructureKey(items),
      card: card,
      listEl: listEl,
      emptyEl: emptyEl,
      toastEl: toastEl,
      searchBtn: searchBtn,
      searchBar: searchBar,
      searchInput: searchInput,
      searchClearBtn: searchClearBtn,
      moreBtn: moreBtn,
      menuEl: menuEl,
      pauseAllBtn: pauseAllBtn,
      rows: rows,
      searchOpen: false,
      searchQuery: "",
      menuOpen: false,
    };

    if (dlSessionUi.searchOpen) {
      dlRefs.searchOpen = true;
      dlRefs.searchQuery = dlSessionUi.searchQuery || "";
      searchBar.hidden = false;
      searchInput.value = dlRefs.searchQuery;
      searchBtn.classList.add("is-active");
      searchBtn.setAttribute("aria-pressed", "true");
    }
    if (dlSessionUi.menuOpen) {
      dlRefs.menuOpen = true;
      menuEl.hidden = false;
      moreBtn.classList.add("is-active");
      moreBtn.setAttribute("aria-expanded", "true");
    }
    dlApplyFilter();
  }

  function patchDownloads(content) {
    if (typeof content.width === "number" && content.width > 0 && content.width !== width) return false;
    var items = Array.isArray(content.items) ? content.items : [];
    var key = downloadsStructureKey(items);
    if (!dlRefs || dlRefs.key !== key) return false;
    dlSetCaret(dlRefs.card, content);
    var filterDirty = false;
    for (var i = 0; i < items.length; i++) {
      var item = items[i];
      var r = dlRefs.rows[i];
      if (!r) return false;
      var name = item.fileName || "";
      if (r.nameEl.textContent !== name) r.nameEl.textContent = name;
      var nextTitle = dlIsActive(item.state) ? MB.t("overlay.downloadsOpenWhenDoneHint") : name;
      if (r.nameEl.title !== nextTitle) r.nameEl.title = nextTitle;
      var statusText = dlStatusText(item);
      if (r.statusEl.textContent !== statusText) r.statusEl.textContent = statusText;
      r.statusEl.classList.toggle("failed", item.state === "failed");
      dlUpdateBadge(r.badgeEl, item);
      r.openWhenDone = !!item.openWhenDone;
      if (r.openDoneBtn) {
        r.openDoneBtn.hidden = !(dlIsActive(item.state) && r.openWhenDone);
      }
      if (r.barEl && r.fillEl) {
        var fraction = L.downloadFraction(item);
        r.barEl.classList.toggle("unknown", fraction === null);
        r.barEl.classList.toggle("paused", item.state === "paused");
        r.fillEl.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      }
      var nextSearch = (name + " " + (item.url || "")).toLowerCase();
      if (r.searchText !== nextSearch) {
        r.searchText = nextSearch;
        filterDirty = true;
      }
    }
    if (dlRefs.pauseAllBtn) {
      dlRefs.pauseAllBtn.disabled = !items.some(function (it) { return it.state === "inProgress"; });
    }
    if (filterDirty) dlApplyFilter();
    current = content;
    return true;
  }

  function downloadRow(item) {
    var active = dlIsActive(item.state);
    var id = String(item.id);
    var name = item.fileName || "";
    var row = el("div", "dl-item" + (active ? " is-active" : "") + (item.state === "paused" ? " is-paused" : ""));
    row.appendChild(dlMakeFileIcon(item.state));

    var main = el("div", "dl-main");
    var nameRow = el("div", "dl-name-row");
    var titleWrap = el("div", "dl-title-wrap");
    var nameEl = el("span", "dl-name" + (active ? " is-toggleable" : ""), name);
    nameEl.title = active ? MB.t("overlay.downloadsOpenWhenDoneHint") : name;
    titleWrap.appendChild(nameEl);

    var badgeEl = el("span", "dl-accel-badge");
    dlUpdateBadge(badgeEl, item);
    titleWrap.appendChild(badgeEl);
    nameRow.appendChild(titleWrap);

    var rowActions = el("div", "dl-row-actions");
    if (item.state === "inProgress") {
      rowActions.appendChild(dlRowIconButton("pause", "overlay.pause", function () {
        MB.send({ cmd: "pauseDownload", id: id });
      }));
      rowActions.appendChild(dlRowIconButton("close", "overlay.cancel", function () {
        MB.send({ cmd: "cancelDownload", id: id });
      }));
    } else if (item.state === "paused") {
      rowActions.appendChild(dlRowIconButton("play", "overlay.resume", function () {
        MB.send({ cmd: "resumeDownload", id: id });
      }));
      rowActions.appendChild(dlRowIconButton("close", "overlay.cancel", function () {
        MB.send({ cmd: "cancelDownload", id: id });
      }));
    } else if (item.state === "completed") {
      rowActions.appendChild(dlRowIconButton("folder", "overlay.downloadsShowInFolder", function () {
        MB.send({ cmd: "showDownload", id: id });
        close();
      }));
      rowActions.appendChild(dlRowIconButton("close", "overlay.downloadsRemove", function () {
        MB.send({ cmd: "removeDownload", id: id });
      }));
    } else if (item.state === "cancelled" || item.state === "failed") {
      rowActions.appendChild(dlRowIconButton("retry", "overlay.downloadsRetry", function () {
        MB.send({ cmd: "retryDownload", id: id });
      }));
    }
    nameRow.appendChild(rowActions);
    main.appendChild(nameRow);

    var statusRow = el("div", "dl-status-row");
    var statusEl = el("span", "dl-status", dlStatusText(item));
    if (item.state === "failed") statusEl.classList.add("failed");
    statusRow.appendChild(statusEl);

    var rowState = {
      node: row,
      nameEl: nameEl,
      badgeEl: badgeEl,
      statusEl: statusEl,
      openDoneBtn: null,
      barEl: null,
      fillEl: null,
      openWhenDone: !!item.openWhenDone,
      searchText: (name + " " + (item.url || "")).toLowerCase(),
    };

    if (active) {
      var openDoneBtn = el("button", "dl-open-when-done", MB.t("overlay.downloadsOpenWhenDone"));
      openDoneBtn.type = "button";
      openDoneBtn.hidden = !rowState.openWhenDone;
      openDoneBtn.title = MB.t("overlay.downloadsOpenWhenDoneHint");
      openDoneBtn.addEventListener("click", function (e) {
        e.stopPropagation();
        MB.send({ cmd: "toggleOpenWhenDone", id: id });
        dlShowToast(MB.t("overlay.downloadsOpenWhenDoneCanceled"));
      });
      statusRow.appendChild(openDoneBtn);
      rowState.openDoneBtn = openDoneBtn;

      nameEl.addEventListener("dblclick", function (e) {
        e.stopPropagation();
        var nextOpen = !rowState.openWhenDone;
        MB.send({ cmd: "toggleOpenWhenDone", id: id });
        dlShowToast(MB.t(nextOpen ? "overlay.downloadsOpenWhenDoneToast" : "overlay.downloadsOpenWhenDoneCanceled"));
      });
    }
    main.appendChild(statusRow);

    if (active) {
      var barEl = el("div", "dl-bar" + (item.state === "paused" ? " paused" : ""));
      var fillEl = el("span");
      var fraction = L.downloadFraction(item);
      if (fraction === null) barEl.classList.add("unknown");
      fillEl.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      barEl.appendChild(fillEl);
      main.appendChild(barEl);
      rowState.barEl = barEl;
      rowState.fillEl = fillEl;
    }

    if (item.state === "completed") {
      var links = el("div", "dl-links");
      var openLink = el("button", "dl-link", MB.t("overlay.downloadsOpenFile"));
      openLink.type = "button";
      openLink.addEventListener("click", function () {
        MB.send({ cmd: "openDownload", id: id });
        close();
      });
      links.appendChild(openLink);

      var folderLink = el("button", "dl-link");
      folderLink.type = "button";
      folderLink.appendChild(icon("folder"));
      folderLink.appendChild(el("span", "", MB.t("overlay.downloadsShowInFolder")));
      folderLink.addEventListener("click", function () {
        MB.send({ cmd: "showDownload", id: id });
        close();
      });
      links.appendChild(folderLink);
      main.appendChild(links);

      row.addEventListener("dblclick", function (e) {
        if (e.target && e.target.closest && e.target.closest("button")) return;
        MB.send({ cmd: "openDownload", id: id });
        close();
      });
    } else if (item.state === "cancelled" || item.state === "failed") {
      var retryLinks = el("div", "dl-links");
      var retryLink = el("button", "dl-link", MB.t("overlay.downloadsRetry"));
      retryLink.type = "button";
      retryLink.addEventListener("click", function () {
        MB.send({ cmd: "retryDownload", id: id });
      });
      retryLinks.appendChild(retryLink);
      main.appendChild(retryLinks);
    }

    row.appendChild(main);
    return rowState;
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
  // Native Context Menu
  // ------------------------------------------------------------------

  function swatchColor(color) {
    if (typeof color !== "string" || !color) return null;
    if (/^#[0-9a-f]{3,8}$/i.test(color.trim())) return color.trim();
    return groupColorVar(color);
  }

  var ACTION_ICONS = {
    newTabRight: "plus",
    newTab: "plus",
    groupNewTab: "plus",
    addToNewGroup: "folder",
    addToGroup: "folder",
    removeFromGroup: "folder",
    groupUngroup: "folder",
    openInSplit: "split",
    openLinkSplit: "split",
    reloadTab: "reload",
    reload: "reload",
    toggleMute: "volumeOff",
    togglePin: "pin",
    sleepTab: "moon",
    duplicateTab: "copy",
    bookmarkTab: "star",
    copyUrl: "link",
    copyLink: "link",
    copyImageUrl: "link",
    closeTab: "close",
    closeOtherTabs: "close",
    closeTabsRight: "close",
    groupClose: "trash",
    reopenClosedTab: "undo",
    undo: "undo",
    groupRename: "edit",
    groupColor: "palette",
    openLinkNewTab: "plus",
    openLinkPrivate: "private",
    openImageNewTab: "image",
    saveImageAs: "save",
    savePageAs: "save",
    copy: "copy",
    cut: "cut",
    paste: "paste",
    selectAll: "selectAll",
    searchSelection: "search",
    back: "back",
    forward: "forward",
    print: "print",
    viewSource: "code",
    inspect: "inspect",
    customizeNewTab: "palette",
    openStats: "chart",
    openSettings: "settings",
  };

  function resolveCtxIcon(item) {
    if (item.icon && CTX_ICONS[item.icon]) return item.icon;
    var act = item.id || item.action;
    if (act && ACTION_ICONS[act]) return ACTION_ICONS[act];
    if (Array.isArray(item.submenu) || Array.isArray(item.children)) {
      var first = (item.submenu || item.children)[0];
      if (first && first.action === "groupColor") return "palette";
      return "folder";
    }
    return null;
  }

  function buildCtxIconSlot(item) {
    var slot = el("span", "ctx-icon");
    slot.setAttribute("aria-hidden", "true");
    var sw = swatchColor(item.color);
    var iconName = resolveCtxIcon(item);
    if (sw) {
      var dot = el("span", "ctx-swatch");
      dot.style.setProperty("--swatch-color", sw);
      slot.appendChild(dot);
    } else if (iconName && CTX_ICONS[iconName]) {
      slot.appendChild(makeSvgIcon(iconName));
    }
    return slot;
  }

  function ctxTriggerAction(item) {
    if (!item || item.disabled) return;
    var actionName = item.id || item.action;
    if (!actionName) return;
    if (ctxRefs) ctxRefs.acted = true;
    MB.send({
      cmd: "contextMenuAction",
      action: actionName,
      tabId: item.tabId != null ? item.tabId : null,
      groupId: item.groupId != null ? item.groupId : null,
      value: item.value != null ? item.value : null,
      url: item.url != null ? item.url : null,
    });
  }

  function ctxClearFocus(entries) {
    if (!entries) return;
    for (var i = 0; i < entries.length; i++) {
      entries[i].row.classList.remove("is-focused");
    }
  }

  function ctxFocusEntry(listName, idx) {
    if (!ctxRefs) return;
    var entries = listName === "sub" ? ctxRefs.subEntries : ctxRefs.mainEntries;
    if (!entries || !entries.length) return;
    ctxClearFocus(ctxRefs.mainEntries);
    ctxClearFocus(ctxRefs.subEntries);
    ctxRefs.activeList = listName;
    if (listName === "sub") {
      ctxRefs.subIndex = idx;
      if (ctxRefs.openParentRow) ctxRefs.openParentRow.classList.add("is-open");
    } else {
      ctxRefs.mainIndex = idx;
    }
    var target = entries[idx];
    if (target && target.row) {
      target.row.classList.add("is-focused");
      if (typeof target.row.focus === "function") target.row.focus({ preventScroll: true });
    }
  }

  function ctxMoveFocus(delta) {
    if (!ctxRefs) return;
    var listName = ctxRefs.activeList === "sub" && ctxRefs.subEntries.length ? "sub" : "main";
    var entries = listName === "sub" ? ctxRefs.subEntries : ctxRefs.mainEntries;
    if (!entries.length) return;
    var cur = listName === "sub" ? ctxRefs.subIndex : ctxRefs.mainIndex;
    var len = entries.length;
    var step = delta >= 0 ? 1 : -1;
    for (var tries = 0; tries < len; tries++) {
      cur = cur < 0 ? (step > 0 ? 0 : len - 1) : (cur + step + len) % len;
      if (!entries[cur].item.disabled) {
        ctxFocusEntry(listName, cur);
        return;
      }
    }
  }

  function ctxCloseSubmenu(refocusParent) {
    if (!ctxRefs) return;
    if (ctxRefs.subHoverTimer) {
      clearTimeout(ctxRefs.subHoverTimer);
      ctxRefs.subHoverTimer = null;
    }
    if (ctxRefs.openSub) {
      ctxRefs.openSub.remove();
      ctxRefs.openSub = null;
    }
    if (ctxRefs.openParentRow) {
      ctxRefs.openParentRow.classList.remove("is-open");
      ctxRefs.openParentRow.setAttribute("aria-expanded", "false");
    }
    var parentIdx = ctxRefs.openParentIndex;
    ctxRefs.openParentRow = null;
    ctxRefs.openParentIndex = -1;
    ctxRefs.subEntries = [];
    ctxRefs.subIndex = -1;
    ctxRefs.activeList = "main";
    if (refocusParent && parentIdx >= 0 && parentIdx < ctxRefs.mainEntries.length) {
      ctxFocusEntry("main", parentIdx);
    }
    lastHeight = 0;
    reportSize();
  }

  function ctxIsSep(item) {
    return !item || item.type === "sep" || item.type === "separator";
  }

  function ctxChildren(item) {
    if (!item) return [];
    if (Array.isArray(item.children)) return item.children;
    if (Array.isArray(item.submenu)) return item.submenu;
    return [];
  }

  function ctxIsSubmenu(item) {
    return !!item && (item.type === "submenu" || Array.isArray(item.children) || Array.isArray(item.submenu));
  }

  function ctxOpenSubmenu(entryIdx, focusFirst) {
    if (!ctxRefs) return;
    var entry = ctxRefs.mainEntries[entryIdx];
    if (!entry || !ctxIsSubmenu(entry.item) || entry.item.disabled) return;
    if (ctxRefs.openParentIndex === entryIdx && ctxRefs.openSub) {
      if (focusFirst && ctxRefs.subEntries.length) {
        for (var k = 0; k < ctxRefs.subEntries.length; k++) {
          if (!ctxRefs.subEntries[k].item.disabled) {
            ctxFocusEntry("sub", k);
            break;
          }
        }
      }
      return;
    }
    ctxCloseSubmenu(false);

    var children = ctxChildren(entry.item);
    var sub = el("div", "ctx-submenu ctx-enter");
    sub.setAttribute("role", "menu");
    sub.addEventListener("mouseenter", function () {
      if (ctxRefs && ctxRefs.subHoverTimer) {
        clearTimeout(ctxRefs.subHoverTimer);
        ctxRefs.subHoverTimer = null;
      }
    });
    var subEntries = [];

    children.forEach(function (child) {
      if (ctxIsSep(child)) {
        var sep = el("div", "ctx-sep");
        sep.setAttribute("role", "separator");
        sub.appendChild(sep);
        return;
      }
      var cRow = buildCtxRow(child, false);
      var cIdx = subEntries.length;
      cRow.addEventListener("mouseenter", function () {
        if (!child.disabled) ctxFocusEntry("sub", cIdx);
      });
      cRow.addEventListener("click", function (e) {
        e.preventDefault();
        e.stopPropagation();
        ctxTriggerAction(child);
      });
      sub.appendChild(cRow);
      subEntries.push({ item: child, row: cRow });
    });

    var menuW = ctxRefs.menu.offsetWidth || 240;
    var panelW = panel.offsetWidth || width || 256;
    var useInline = panelW - menuW < 160;
    if (useInline) {
      sub.classList.add("is-inline");
      entry.row.insertAdjacentElement("afterend", sub);
    } else {
      sub.style.top = Math.max(0, entry.row.offsetTop - 5) + "px";
      ctxRefs.menu.appendChild(sub);
    }

    entry.row.classList.add("is-open");
    entry.row.setAttribute("aria-expanded", "true");
    ctxRefs.openSub = sub;
    ctxRefs.openParentRow = entry.row;
    ctxRefs.openParentIndex = entryIdx;
    ctxRefs.subEntries = subEntries;
    ctxRefs.subIndex = -1;

    if (focusFirst && subEntries.length) {
      for (var i = 0; i < subEntries.length; i++) {
        if (!subEntries[i].item.disabled) {
          ctxFocusEntry("sub", i);
          break;
        }
      }
    }
    lastHeight = 0;
    reportSize();
  }

  function buildCtxRow(item, isSubmenu) {
    var row = el("button", "ctx-item");
    row.type = "button";
    row.setAttribute("role", "menuitem");
    if (item.disabled) {
      row.classList.add("is-disabled");
      row.disabled = true;
      row.setAttribute("aria-disabled", "true");
    }
    if (item.danger) row.classList.add("is-danger");
    if (isSubmenu) {
      row.classList.add("has-submenu");
      row.setAttribute("aria-haspopup", "menu");
      row.setAttribute("aria-expanded", "false");
    }
    row.appendChild(buildCtxIconSlot(item));
    row.appendChild(el("span", "ctx-label", item.label || ""));
    if (isSubmenu) {
      var chev = el("span", "ctx-chevron");
      chev.setAttribute("aria-hidden", "true");
      chev.appendChild(makeSvgIcon("chevronRight"));
      row.appendChild(chev);
    } else if (item.shortcut) {
      row.appendChild(el("span", "ctx-shortcut", item.shortcut));
    }
    return row;
  }

  function renderContextMenu(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    var menu = el("div", "ctx-menu ctx-enter");
    menu.setAttribute("role", "menu");
    var mainEntries = [];

    items.forEach(function (item) {
      if (!item) return;
      if (ctxIsSep(item)) {
        var sep = el("div", "ctx-sep");
        sep.setAttribute("role", "separator");
        menu.appendChild(sep);
        return;
      }
      var isSub = ctxIsSubmenu(item);
      var row = buildCtxRow(item, isSub);
      var idx = mainEntries.length;
      row.addEventListener("mouseenter", function () {
        if (!ctxRefs) return;
        if (ctxRefs.subHoverTimer) {
          clearTimeout(ctxRefs.subHoverTimer);
          ctxRefs.subHoverTimer = null;
        }
        if (!item.disabled) ctxFocusEntry("main", idx);
        if (isSub && !item.disabled) {
          ctxRefs.subHoverTimer = setTimeout(function () {
            if (ctxRefs) ctxRefs.subHoverTimer = null;
            ctxOpenSubmenu(idx, false);
          }, 70);
        } else if (ctxRefs.openSub) {
          ctxRefs.subHoverTimer = setTimeout(function () {
            if (ctxRefs) ctxRefs.subHoverTimer = null;
            ctxCloseSubmenu(false);
          }, 90);
        }
      });
      row.addEventListener("click", function (e) {
        e.preventDefault();
        e.stopPropagation();
        if (isSub) {
          if (ctxRefs && ctxRefs.openParentIndex === idx && ctxRefs.openSub) {
            ctxCloseSubmenu(true);
          } else {
            ctxOpenSubmenu(idx, true);
          }
        } else {
          ctxTriggerAction(item);
        }
      });
      menu.appendChild(row);
      mainEntries.push({ item: item, row: row });
    });

    panel.appendChild(menu);
    ctxRefs = {
      menu: menu,
      mainEntries: mainEntries,
      mainIndex: -1,
      subEntries: [],
      subIndex: -1,
      openSub: null,
      openParentRow: null,
      openParentIndex: -1,
      activeList: "main",
      subHoverTimer: null,
      acted: false,
    };
  }

  // ------------------------------------------------------------------
  // Login Save / Update & 1-Click Autofill Popups
  // ------------------------------------------------------------------

  function buildPwHeader(titleText, onClose) {
    var head = el("div", "pw-head");
    var chip = el("span", "pw-chip");
    chip.setAttribute("aria-hidden", "true");
    chip.appendChild(makeSvgIcon("key"));
    head.appendChild(chip);
    head.appendChild(el("h2", "pw-title", titleText));
    var closeBtn = el("button", "icon-btn pw-close");
    closeBtn.type = "button";
    closeBtn.title = MB.t("overlay.close");
    closeBtn.setAttribute("aria-label", closeBtn.title);
    closeBtn.appendChild(icon("close"));
    closeBtn.addEventListener("click", onClose);
    head.appendChild(closeBtn);
    return head;
  }

  function renderPasswordPrompt(content) {
    var isUpdate = !!content.isUpdate;
    var host = content.host || "";
    var origin = content.origin || "";
    var card = el("div", "pw-card pw-enter");

    function sendAction(action, extra) {
      var payload = Object.assign({
        cmd: "passwordPromptAction",
        action: action,
        origin: origin,
      }, extra || {});
      MB.send(payload);
      close();
    }

    var titleText = MB.t(isUpdate ? "loginPopup.updateTitle" : "loginPopup.saveTitle", { host: host });
    card.appendChild(buildPwHeader(titleText, function () {
      sendAction("notNow");
    }));

    var fields = el("div", "pw-fields");

    var userLabel = el("label", "field-label", MB.t("loginPopup.usernameLabel"));
    var userInput = el("input", "field");
    userInput.type = "text";
    userInput.spellcheck = false;
    userInput.setAttribute("autocomplete", "off");
    userInput.value = content.username || "";
    userLabel.appendChild(userInput);
    fields.appendChild(userLabel);

    var passLabel = el("label", "field-label", MB.t("loginPopup.passwordLabel"));
    var passWrap = el("div", "pw-pass-wrap");
    var passInput = el("input", "field pw-pass-input");
    passInput.type = "password";
    passInput.spellcheck = false;
    passInput.setAttribute("autocomplete", "off");
    passInput.value = content.password || "";

    var visible = false;
    var eyeBtn = el("button", "icon-btn pw-eye-btn");
    eyeBtn.type = "button";
    function syncEye() {
      passInput.type = visible ? "text" : "password";
      eyeBtn.textContent = "";
      eyeBtn.appendChild(makeSvgIcon(visible ? "eyeOff" : "eye"));
      var lbl = MB.t(visible ? "loginPopup.hidePassword" : "loginPopup.showPassword");
      eyeBtn.title = lbl;
      eyeBtn.setAttribute("aria-label", lbl);
      eyeBtn.setAttribute("aria-pressed", visible ? "true" : "false");
    }
    syncEye();
    eyeBtn.addEventListener("click", function () {
      visible = !visible;
      syncEye();
    });

    passWrap.appendChild(passInput);
    passWrap.appendChild(eyeBtn);
    passLabel.appendChild(passWrap);
    fields.appendChild(passLabel);
    card.appendChild(fields);

    function submitSave() {
      sendAction("save", {
        username: userInput.value,
        password: passInput.value,
      });
    }

    function onFieldKey(e) {
      if (e.key === "Enter") {
        e.preventDefault();
        submitSave();
      }
    }
    userInput.addEventListener("keydown", onFieldKey);
    passInput.addEventListener("keydown", onFieldKey);

    var actions = el("div", "pw-actions");
    actions.appendChild(button("btn", MB.t("loginPopup.notNow"), function () {
      sendAction("notNow");
    }));
    actions.appendChild(button("btn primary", MB.t(isUpdate ? "loginPopup.update" : "loginPopup.save"), submitSave));
    card.appendChild(actions);

    var foot = el("div", "pw-foot");
    foot.appendChild(button("pw-link-btn", MB.t("loginPopup.neverSite"), function () {
      sendAction("never");
    }));
    card.appendChild(foot);

    panel.appendChild(card);
    pwRefs = {
      kind: "prompt",
      userInput: userInput,
      passInput: passInput,
    };

    setTimeout(function () {
      if (pwRefs && pwRefs.userInput && !pwRefs.userInput.value) {
        pwRefs.userInput.focus();
      }
    }, 0);
  }

  function renderPasswordAutofill(content) {
    var host = content.host || "";
    var origin = content.origin || "";
    var entries = Array.isArray(content.entries) ? content.entries : [];
    var card = el("div", "pw-card pw-autofill pw-enter");

    card.appendChild(buildPwHeader(MB.t("loginPopup.autofillTitle", { host: host }), function () {
      close();
    }));

    var rows = [];
    if (entries.length) {
      card.appendChild(el("p", "pw-hint", MB.t("loginPopup.autofillHint")));
      var list = el("div", "pw-accounts");
      list.setAttribute("role", "listbox");
      entries.forEach(function (entry) {
        var row = el("button", "pw-account");
        row.type = "button";
        row.setAttribute("role", "option");
        var avatar = el("span", "pw-account-icon");
        avatar.setAttribute("aria-hidden", "true");
        avatar.appendChild(makeSvgIcon("user"));
        row.appendChild(avatar);

        var body = el("span", "pw-account-body");
        body.appendChild(el("span", "pw-account-user", entry.username || host));
        body.appendChild(el("span", "pw-account-dots", "\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022"));
        row.appendChild(body);

        var chev = el("span", "pw-account-chev");
        chev.setAttribute("aria-hidden", "true");
        chev.appendChild(makeSvgIcon("chevronRight"));
        row.appendChild(chev);

        row.addEventListener("click", function () {
          MB.send({
            cmd: "passwordPromptAction",
            action: "fill",
            origin: origin,
            entryId: entry.id,
          });
          close();
        });
        list.appendChild(row);
        rows.push(row);
      });
      card.appendChild(list);
    } else {
      card.appendChild(el("p", "pw-empty", MB.t("loginPopup.noSaved")));
    }

    var foot = el("div", "pw-foot");
    foot.appendChild(button("pw-link-btn", MB.t("loginPopup.manageVault"), function () {
      MB.send({ cmd: "passwordPromptAction", action: "manage", origin: origin });
      current = null;
      MB.send({ cmd: "closeOverlay", focus: false });
    }));
    card.appendChild(foot);

    panel.appendChild(card);
    pwRefs = {
      kind: "autofill",
      rows: rows,
      selected: -1,
    };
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
    if (!current || current.panel !== content.panel) {
      openedAt = Date.now();
      dlSessionUi = { searchOpen: false, searchQuery: "", menuOpen: false };
    }

    var dlFocusSearch = content.panel === "downloads" &&
      dlRefs && dlRefs.searchInput && document.activeElement === dlRefs.searchInput;
    var dlSelStart = dlFocusSearch ? dlRefs.searchInput.selectionStart : null;
    var dlSelEnd = dlFocusSearch ? dlRefs.searchInput.selectionEnd : null;

    current = content;
    if (content.appearance) MB.applyAppearance(content.appearance);
    var panelWidth = width;
    if (typeof content.width === "number" && content.width > 0) {
      width = content.width;
      panelWidth = width;
    } else if (content.panel === "hoverCard") {
      panelWidth = 260;
    } else if (content.panel === "contextMenu") {
      panelWidth = 256;
    } else if (content.panel === "passwordPrompt" || content.panel === "passwordAutofill") {
      panelWidth = 336;
    } else if (content.panel === "downloads") {
      panelWidth = 368;
    }
    panel.style.width = panelWidth + "px";
    panel.textContent = "";
    panel.dataset.panel = content.panel || "";
    document.documentElement.dataset.overlayPanel = content.panel || "";
    delete panel.dataset.state;
    if (ctxRefs && ctxRefs.subHoverTimer) clearTimeout(ctxRefs.subHoverTimer);
    dlClearToastTimers();
    findInput = null;
    findCount = null;
    shieldRefs = null;
    dlRefs = null;
    tsRefs = null;
    ctxRefs = null;
    pwRefs = null;

    var customAnim = false;
    switch (content.panel) {
      case "suggestions": renderSuggestions(content); break;
      case "find": renderFind(content); break;
      case "bookmark": renderBookmark(content); break;
      case "shield": renderShield(content); break;
      case "downloads": renderDownloads(content, shouldAnimate); customAnim = true; break;
      case "tabSearch": renderTabSearch(content); break;
      case "hoverCard": renderHoverCard(content); break;
      case "contextMenu": renderContextMenu(content); customAnim = true; break;
      case "passwordPrompt": renderPasswordPrompt(content); customAnim = true; break;
      case "passwordAutofill": renderPasswordAutofill(content); customAnim = true; break;
      default: return;
    }
    if (dlFocusSearch && dlRefs && dlRefs.searchInput && dlRefs.searchOpen) {
      dlRefs.searchInput.focus();
      if (typeof dlSelStart === "number" && typeof dlSelEnd === "number") {
        dlRefs.searchInput.setSelectionRange(dlSelStart, dlSelEnd);
      }
    }
    panel.hidden = false;
    if (shouldAnimate && !customAnim) triggerPopEnter();
    else panel.classList.remove("mb-pop-enter");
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
    // Ignore transient WebView2 focus-handoff blur events right after opening.
    if (Date.now() - openedAt < 300) return;
    var p = current.panel;
    if (p === "contextMenu" && ctxRefs && ctxRefs.acted) return;
    if (
      p === "bookmark" ||
      p === "shield" ||
      p === "downloads" ||
      p === "tabSearch" ||
      p === "contextMenu" ||
      p === "passwordAutofill"
    ) {
      if (p === "bookmark") {
        var input = panel.querySelector("input");
        if (input) MB.send({ cmd: "saveBookmark", title: input.value });
      }
      MB.send({ cmd: "closeOverlay", focus: false }); // let window.ov.hide() clear current cleanly
    }
  });

  window.addEventListener("keydown", function (e) {
    if (current && current.panel === "contextMenu" && ctxRefs) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        ctxMoveFocus(1);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        ctxMoveFocus(-1);
        return;
      }
      if (e.key === "ArrowRight") {
        e.preventDefault();
        if (ctxRefs.activeList === "main" && ctxRefs.mainIndex >= 0) {
          ctxOpenSubmenu(ctxRefs.mainIndex, true);
        }
        return;
      }
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        if (ctxRefs.openSub) ctxCloseSubmenu(true);
        return;
      }
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        if (ctxRefs.activeList === "sub" && ctxRefs.subIndex >= 0) {
          var subEnt = ctxRefs.subEntries[ctxRefs.subIndex];
          if (subEnt) ctxTriggerAction(subEnt.item);
        } else if (ctxRefs.mainIndex >= 0) {
          var mainEnt = ctxRefs.mainEntries[ctxRefs.mainIndex];
          if (mainEnt) {
            if (mainEnt.item.type === "submenu") ctxOpenSubmenu(ctxRefs.mainIndex, true);
            else ctxTriggerAction(mainEnt.item);
          }
        }
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        if (ctxRefs.openSub) ctxCloseSubmenu(true);
        else close();
        return;
      }
    }

    if (current && current.panel === "passwordAutofill" && pwRefs && pwRefs.rows && pwRefs.rows.length) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        var count = pwRefs.rows.length;
        var next = pwRefs.selected < 0
          ? (e.key === "ArrowDown" ? 0 : count - 1)
          : (pwRefs.selected + (e.key === "ArrowDown" ? 1 : -1) + count) % count;
        pwRefs.selected = next;
        pwRefs.rows[next].focus();
        return;
      }
    }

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
      if (current && current.panel === "downloads" && dlRefs) {
        if (dlRefs.menuOpen) {
          dlSetMenuOpen(false);
          return;
        }
        if (dlRefs.searchOpen) {
          dlSetSearchOpen(false, false);
          return;
        }
      }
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
      if (ctxRefs && ctxRefs.subHoverTimer) clearTimeout(ctxRefs.subHoverTimer);
      dlClearToastTimers();
      dlSessionUi = { searchOpen: false, searchQuery: "", menuOpen: false };
      current = null;
      openedAt = 0;
      panel.classList.remove("mb-pop-enter");
      panel.hidden = true;
      panel.textContent = "";
      delete document.documentElement.dataset.overlayPanel;
      findInput = null;
      findCount = null;
      shieldRefs = null;
      dlRefs = null;
      tsRefs = null;
      ctxRefs = null;
      pwRefs = null;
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
      } else if (current.panel === "passwordPrompt" && pwRefs && pwRefs.kind === "prompt") {
        current = Object.assign({}, current, {
          username: pwRefs.userInput.value,
          password: pwRefs.passInput.value,
        });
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
