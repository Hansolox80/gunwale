// The overlay view: one small privileged page that renders whichever panel
// Rust asks for (address bar suggestions, find bar, tab search, hover card,
// context menus, login popups and the bookmark / blocker / downloads
// popovers). Rust pushes content with window.ov.show(); the page lays it out
// at the given width and reports its height, and only then is the view placed
// and shown. window.ov.hide() drops everything the panel held.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var root = document.documentElement;
  var panel = document.getElementById("panel");

  var current = null; // content of the panel on screen
  var refs = null; // nodes and state owned by that panel
  var timer = 0; // the panel's only timer (typing pause, submenu dwell, toast)
  var openedAt = 0; // guards against the WebView2 focus-handoff blur
  var shownAt = 0; // when what is on the screen now appeared
  var width = 320; // last width sent by Rust
  var lastHeight = 0;

  // ------------------------------------------------------------------
  // Icons: one path each, on a 16px grid
  // ------------------------------------------------------------------

  function circle(x, y, r) {
    return "M" + (x - r) + " " + y + "a" + r + " " + r + " 0 1 0 " + 2 * r + " 0a" + r + " " + r + " 0 1 0 " + -2 * r + " 0";
  }

  function box(x, y, w, h, r) {
    var a = "a" + r + " " + r + " 0 0 1 ";
    return "M" + (x + r) + " " + y + "h" + (w - 2 * r) + a + r + " " + r + "v" + (h - 2 * r) + a + -r + " " + r +
      "h" + -(w - 2 * r) + a + -r + " " + -r + "v" + -(h - 2 * r) + a + r + " " + -r;
  }

  var ICONS = {
    search: circle(7.2, 7.2, 4.2) + "M10.4 10.4l3 3",
    globe: circle(8, 8, 5.5) + "M2.5 8h11M8 2.5c1.6 1.6 2.3 3.4 2.3 5.5S9.6 11.9 8 13.5C6.4 11.9 5.7 10.1 5.7 8S6.4 4.1 8 2.5Z",
    clock: circle(8, 8, 5.5) + "M8 5v3.2l2 1.3",
    rewind: "M2.9 6.4a5.4 5.4 0 1 1-.2 2.7M2.6 3.3v3.2h3.2M8.1 5.2V8l2 1.3",
    star: "M8 2.6l1.6 3.4 3.7.4-2.8 2.5.8 3.7L8 10.7l-3.3 1.9.8-3.7-2.8-2.5 3.7-.4Z",
    shield: "M8 2.3 3.3 4.1v3.6c0 3 2 5.2 4.7 6 2.7-.8 4.7-3 4.7-6V4.1Z",
    lock: box(3.8, 7, 8.4, 6.2, 1.2) + "M5.7 7V5.3a2.3 2.3 0 0 1 4.6 0V7",
    warning: "M8 2.8 14 13H2ZM8 6.8v2.8M8 11.3h.01",
    key: circle(5.4, 8, 2.6) + "M8 8h5.5M11.5 8v2.2M13.5 8v1.6",
    user: circle(8, 5.4, 2.4) + "M3.2 13.2a4.8 4.8 0 0 1 9.6 0",
    file: "M4.5 2.5h4.6l2.4 2.4v8.6h-7ZM9 2.5V5h2.5",
    folder: "M2.5 4.8a1 1 0 0 1 1-1h2.7l1.3 1.4h5a1 1 0 0 1 1 1v5.3a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1Z",
    diamond: "M8 2.8 13.2 8 8 13.2 2.8 8Z",
    up: "M4.5 10 8 6.5l3.5 3.5",
    down: "M4.5 6 8 9.5 11.5 6",
    chevron: "M6.2 4l4 4-4 4",
    close: "M4.5 4.5l7 7M11.5 4.5l-7 7",
    more: "M3.5 8h.01M8 8h.01M12.5 8h.01",
    pause: "M5.5 3.5v9M10.5 3.5v9",
    play: "M5.2 3.6 12.2 8l-7 4.4Z",
    check: "M3.2 8.4 6.5 11.7 12.8 4.6",
    moon: "M13 9.6A5.5 5.5 0 0 1 6.4 3a5.5 5.5 0 1 0 6.6 6.6Z",
    audio: "M3 6.2h2.2L8.5 3.5v9L5.2 9.8H3ZM10.6 5.6a3.4 3.4 0 0 1 0 4.8M12.3 4a5.6 5.6 0 0 1 0 8",
    muted: "M3 6.2h2.2L8.5 3.5v9L5.2 9.8H3ZM10.5 6.3l3.2 3.4M13.7 6.3l-3.2 3.4",
    eye: "M1.8 8S4 3.8 8 3.8 14.2 8 14.2 8 12 12.2 8 12.2 1.8 8 1.8 8Z" + circle(8, 8, 1.8),
    eyeOff: "M6.3 4.1A6.3 6.3 0 0 1 8 3.8C12 3.8 14.2 8 14.2 8a11 11 0 0 1-1.7 2.2M9.9 11.9a6 6 0 0 1-1.9.3C4 12.2 1.8 8 1.8 8a11 11 0 0 1 2.6-3M2.5 2.5l11 11",
    plus: "M8 3.5v9M3.5 8h9",
    minus: "M3.5 8h9",
    expand: "M3 6V3h3M10 3h3v3M13 10v3h-3M6 13H3v-3",
    info: circle(8, 8, 5.5) + "M8 7.4v3.6M8 5h.01",
    contrast: circle(8, 8, 5.5) + "M8 2.5v11",
    person: circle(8, 5.5, 2.7) + "M2.8 13.2c.6-2.7 2.6-4.2 5.2-4.2s4.6 1.5 5.2 4.2",
    window: "M2.5 4.8c0-.7.6-1.3 1.3-1.3h8.4c.7 0 1.3.6 1.3 1.3v6.4c0 .7-.6 1.3-1.3 1.3H3.8c-.7 0-1.3-.6-1.3-1.3ZM2.5 6.3h11",
    tabs: "M1.8 12.5h12.4M3 12.5V5.8c0-.9.6-1.5 1.5-1.5h3c.9 0 1.5.6 1.5 1.5v6.7M9 6.8h2.5c.9 0 1.5.6 1.5 1.5v4.2",
    split: box(2, 3, 12, 10, 1.5) + "M8 3v10",
    reload: "M12.8 6.2A5 5 0 1 0 13 9M13 3v3.4H9.6",
    pin: "M5.5 2.8h5l-.8 3.7 1.8 1.8v1.2h-7V8.3l1.8-1.8ZM8 9.5v4.2",
    copy: box(5.5, 5.5, 8, 8, 1.5) + "M10.5 5.5V4A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4v5A1.5 1.5 0 0 0 4 10.5h1.5",
    link: "M6.6 9.4 9.4 6.6M8.8 5.2l1.4-1.4A2.3 2.3 0 1 1 13.4 7L12 8.4M7.2 10.8l-1.4 1.4A2.3 2.3 0 1 1 2.6 9L4 7.6",
    undo: "M3.2 6.2h6.3a3.5 3.5 0 1 1 0 7h-3M5.6 3.7 3 6.2l2.6 2.5",
    back: "M10 3.5 5.5 8l4.5 4.5",
    forward: "M6 3.5 10.5 8 6 12.5",
    save: "M3 3h8l2 2v8H3ZM5.5 3v3.5h5V3M5.5 13V9.5h5V13",
    print: "M4.5 6V2.8h7V6M4.5 11h-.8a1.2 1.2 0 0 1-1.2-1.2V7.2A1.2 1.2 0 0 1 3.7 6h8.6a1.2 1.2 0 0 1 1.2 1.2v2.6a1.2 1.2 0 0 1-1.2 1.2h-.8M4.5 9.2h7v4h-7Z",
    code: "M5.5 4.5 2.3 8l3.2 3.5M10.5 4.5 13.7 8l-3.2 3.5M9.2 3.2 6.8 12.8",
    inspect: box(2.3, 2.8, 11.4, 9.2, 1.4) + "M7.4 6.6l4.4 1.6-1.8.8-.8 1.8Z",
    cut: circle(4.5, 11.5, 1.8) + circle(11.5, 11.5, 1.8) + "M5.6 10 11.6 3M10.4 10 4.4 3",
    paste: box(4, 3.5, 8, 10, 1.3) + "M6 3.5v-1h4v1M6 7.5h4M6 10.2h3",
    selectAll: "M2.5 5V3.2a.7.7 0 0 1 .7-.7H5M11 2.5h1.8a.7.7 0 0 1 .7.7V5M13.5 11v1.8a.7.7 0 0 1-.7.7H11M5 13.5H3.2a.7.7 0 0 1-.7-.7V11" + box(5.5, 5.5, 5, 5, 0.6),
    image: box(2.3, 3, 11.4, 10, 1.4) + circle(5.5, 6.2, 1) + "M3.2 11.5l3.2-3.1 2.2 2.1 2-2 2.2 3",
    chart: "M3 13h10M4.8 13V8.5M8 13V5M11.2 13V6.8",
    settings: circle(8, 8, 2.2) + "M8 2.2v1.6M8 12.2v1.6M2.2 8h1.6M12.2 8h1.6M3.9 3.9 5 5M11 11l1.1 1.1M12.1 3.9 11 5M5 11l-1.1 1.1",
    palette: "M8 2.5a5.5 5.5 0 1 0 0 11h.8a1.5 1.5 0 0 0 1.2-2.4 1.3 1.3 0 0 1 1-2.1h1.2a1.8 1.8 0 0 0 1.3-1.8A5.5 5.5 0 0 0 8 2.5ZM5.5 6.8h.01M8 5.2h.01M10.5 6.4h.01",
    edit: "M10.6 3.2l2.2 2.2-7 7H3.6v-2.2Z",
    trash: "M3 4.5h10M6 4.5V3.2a.7.7 0 0 1 .7-.7h2.6a.7.7 0 0 1 .7.7v1.3M4.4 4.5l.6 8a1 1 0 0 0 1 1h4a1 1 0 0 0 1-1l.6-8",
    download: "M8 3v7M5 7.4 8 10.4l3-3M3.5 12.8h9",
    hat: "M2 7.5h12M4.3 7.5 5.4 3.5h5.2l1.1 4M7.2 11.2h1.6" + circle(5.2, 11.2, 2) + circle(10.8, 11.2, 2),
    ribbon: "M4.2 2.8h7.6v10.4L8 10.4l-3.8 2.8Z",
    photo: "M2.5 5.2h2.4L6 3.5h4l1.1 1.7h2.4v7.6h-11Z" + circle(8, 8.8, 2.2),
    tabList: box(2.5, 3, 11, 10, 2) + "M5.5 7.2 8 9.7l2.5-2.5",
    home: "M3 7.2 8 3l5 4.2V13H9.6V9.8H6.4V13H3Z",
    puzzle: "M3 5.4h2.9a1.7 1.7 0 1 1 3.2 0H12v2.9a1.7 1.7 0 1 1 0 3.2v2H3v-2.3a1.5 1.5 0 1 0 0-3Z",
    place: "M8 13.8S3.8 9.9 3.8 6.6a4.2 4.2 0 0 1 8.4 0c0 3.3-4.2 7.2-4.2 7.2Z" + circle(8, 6.6, 1.5),
    camera: box(1.8, 4, 8.6, 8, 1.4) + "M10.4 7.1l3.8-2.1v6l-3.8-2.1",
    microphone: box(6, 2, 4, 7, 2) + "M3.8 7.4a4.2 4.2 0 0 0 8.4 0M8 11.6V14",
    bell: "M4.2 11V7a3.8 3.8 0 0 1 7.6 0v4M2.8 11h10.4M6.8 13.4h2.4",
    mail: box(2, 3.6, 12, 8.8, 1.3) + "M2.4 4.6 8 8.8l5.6-4.2",
    keys: box(2, 3.5, 12, 9, 1.2) + "M6 3.5V9M10 3.5V9M6 9v3.5M10 9v3.5",
    letter: "M3.4 13 8 3l4.6 10M5 9.6h6",
    download: "M8 2.5v7.6M4.9 7.2 8 10.3l3.1-3.1M2.8 13.3h10.4",
    external: "M9 2.8h4.2V7M13 3 7.6 8.4M11.5 9.2v3a1 1 0 0 1-1 1H3.8a1 1 0 0 1-1-1V5.5a1 1 0 0 1 1-1h3",
    message: "M3.6 3h8.8c.6 0 1.1.5 1.1 1.1v5.8c0 .6-.5 1.1-1.1 1.1H8.2L5 13.6V11H3.6c-.6 0-1.1-.5-1.1-1.1V4.1c0-.6.5-1.1 1.1-1.1Z",
    private: "M2 7.5h12M4.3 7.5 5.4 3.5h5.2l1.1 4M7.2 11.2h1.6" + circle(5.2, 11.2, 2) + circle(10.8, 11.2, 2),
  };

  var SVG_NS = "http://www.w3.org/2000/svg";

  function icon(name) {
    var svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", name === "more" ? "icon icon-more" : "icon");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    var path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", ICONS[name] || "");
    svg.appendChild(path);
    return svg;
  }

  // ------------------------------------------------------------------
  // Building blocks shared by every panel
  // ------------------------------------------------------------------

  function button(cls, label, onClick) {
    var b = el("button", cls, label);
    b.type = "button";
    if (onClick) b.addEventListener("click", onClick);
    return b;
  }

  function setLabel(node, text) {
    node.title = text;
    node.setAttribute("aria-label", text);
  }

  function iconButton(name, titleKey, onClick) {
    var b = button("icon-btn", null, onClick);
    setLabel(b, MB.t(titleKey));
    b.appendChild(icon(name));
    return b;
  }

  // Popover header: a quiet glyph, the title, then icon buttons.
  function head(glyph, title, actions) {
    var h = el("div", "head");
    h.appendChild(glyph);
    h.appendChild(el("h2", "title", title));
    (actions || []).forEach(function (a) { h.appendChild(a); });
    return h;
  }

  // Popover footer: one full-width row that leads to a page.
  function foot(label, onClick) {
    var b = button("foot", null, onClick);
    b.appendChild(el("span", "", label));
    b.appendChild(icon("chevron"));
    return b;
  }

  function textField(value) {
    var input = el("input", "field");
    input.type = "text";
    input.spellcheck = false;
    input.setAttribute("autocomplete", "off");
    input.value = value || "";
    return input;
  }

  function searchField(placeholderKey, labelKey) {
    var input = textField("");
    input.className = "bare-input";
    input.placeholder = MB.t(placeholderKey);
    input.setAttribute("aria-label", MB.t(labelKey));
    return input;
  }

  // Returns the field; `label` is the row with its name.
  function labelled(key, field) {
    field.label = el("label", "field-label", MB.t(key));
    field.label.appendChild(field.wrap || field);
    return field;
  }

  // A password, with a button that shows it.
  function secretField(value) {
    var input = textField(value);
    var eye = button("icon-btn", null, function () { show(input.type === "password"); });
    function show(on) {
      input.type = on ? "text" : "password";
      eye.replaceChildren(icon(on ? "eyeOff" : "eye"));
      setLabel(eye, MB.t(on ? "loginPopup.hidePassword" : "loginPopup.showPassword"));
    }
    show(false);
    input.wrap = el("span", "field-wrap");
    input.wrap.append(input, eye);
    return input;
  }

  function switchRow(key, on) {
    var input = el("input", "switch");
    input.type = "checkbox";
    input.checked = !!on;
    var row = el("label", "switch-row", MB.t(key));
    row.appendChild(input);
    return { row: row, input: input };
  }

  // The panel is a question (`shared/question.js`). Parts that are not there are left out.
  function ask(q) {
    q.content = q.content.filter(Boolean);
    var made = MB.question(panel, q);
    refs = { input: made.focus, buttons: made.buttons, isQuestion: true, no: close, snapshot: function () { return {}; } };
  }

  function setText(node, text) {
    if (node.textContent !== text) node.textContent = text;
  }

  function onEnter(node, fn) {
    node.addEventListener("keydown", function (e) {
      if (e.key !== "Enter") return;
      e.preventDefault();
      fn(e);
    });
  }

  function language() {
    return (MB.meta && MB.meta.language) || "en";
  }

  // The New Tab page has a name and no address, as in the bar.
  function displayUrl(url) {
    if (url === MB.meta.scheme + "://newtab") return "";
    return String(url || "").replace(/^https?:\/\/(www\.)?/i, "").replace(/\/$/, "");
  }

  var GROUP_COLORS = ["blue", "purple", "pink", "red", "orange", "yellow", "green", "teal", "gray"];

  function colorDot(color) {
    var dot = el("span", "dot");
    var key = String(color || "").toLowerCase();
    dot.style.background = /^#[0-9a-f]{3,8}$/.test(key)
      ? key
      : "var(--group-" + (GROUP_COLORS.indexOf(key) >= 0 ? key : "gray") + ")";
    return dot;
  }

  function groupLabel(item) {
    var g = el("span", "group");
    g.appendChild(colorDot(item.groupColor));
    g.appendChild(el("span", "", item.groupName || MB.t("tabs.groupDefaultName")));
    return g;
  }

  // `fallback` is shown until (and unless) the cached favicon has loaded.
  function siteIcon(favicon, fallback) {
    var wrap = el("span", "site-icon");
    wrap.appendChild(fallback);
    if (favicon && MB.isInternal(favicon)) {
      var img = new Image();
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("load", function () { wrap.replaceChildren(img); }, { once: true });
      img.src = favicon;
    }
    return wrap;
  }

  function monogram(title, url) {
    var letter = MB.monogram(title, url);
    var mono = el("span", "mono", letter);
    mono.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(url) || letter)));
    return mono;
  }

  // Explicit close (Escape, a button): the keyboard goes back to the page.
  function close() {
    current = null; // the blur that follows must not act on this panel
    MB.send({ cmd: "closeOverlay", focus: true });
  }

  // `section`: the part of Settings that the row is about.
  function openPage(page, section) {
    MB.send({ cmd: "openPage", page: page, section: section || "" });
    close();
  }

  // Run `fn` after `ms`, replacing whatever the panel had scheduled.
  function later(fn, ms) {
    clearTimeout(timer);
    timer = setTimeout(function () {
      timer = 0;
      if (current && refs) fn();
    }, ms);
  }

  // ------------------------------------------------------------------
  // Size reporting
  // ------------------------------------------------------------------

  function panelHeight() {
    return Math.ceil(panel.getBoundingClientRect().height - 0.01);
  }

  function report() {
    if (!current) return;
    var h = panelHeight();
    if (h > 0 && h !== lastHeight) {
      lastHeight = h;
      MB.send({ cmd: "overlaySize", height: h });
    }
  }

  new ResizeObserver(report).observe(panel);

  // A window too short for the panel gets a scrollable view, not a cut one.
  window.addEventListener("resize", function () {
    root.classList.toggle("is-clipped", !!current && window.innerHeight + 1 < panelHeight());
  });

  // ------------------------------------------------------------------
  // Suggestions (rows are reused while the user types)
  // ------------------------------------------------------------------

  function renderSuggestions(content) {
    panel.setAttribute("role", "listbox");
    refs = { rows: [], items: [] };
    patchSuggestions(content);
  }

  function suggestionRow(index) {
    var row = el("div", "row");
    row.setAttribute("role", "option");
    var lead = el("span", "lead");
    var title = el("span", "row-title");
    var detail = el("span", "row-detail");
    row.append(lead, title, detail);
    // mousedown, not click: the address bar loses focus on mousedown and
    // would close the list before a click arrives.
    row.addEventListener("mousedown", function (e) {
      if (e.button !== 0) return;
      e.preventDefault();
      MB.send({ cmd: "navigate", input: refs.items[index].url });
    });
    panel.appendChild(row);
    return { node: row, lead: lead, leadKey: null, title: title, detail: detail };
  }

  function suggestionText(item) {
    if (item.kind === "search") return [item.title, MB.t("overlay.searchWith", { engine: item.engine })];
    if (item.kind === "url") return [item.title, MB.t("overlay.openAddress")];
    return item.title ? [item.title, displayUrl(item.url)] : [item.url, ""];
  }

  var SUGGESTION_ICONS = { search: "search", url: "globe", bookmark: "star" };

  function patchSuggestions(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    refs.items = items;
    items.forEach(function (item, i) {
      var row = refs.rows[i] || (refs.rows[i] = suggestionRow(i));
      var leadKey = item.kind + "|" + (item.favicon || "");
      if (row.leadKey !== leadKey) {
        row.leadKey = leadKey;
        row.lead.replaceChildren(siteIcon(item.favicon, icon(SUGGESTION_ICONS[item.kind] || "clock")));
      }
      var text = suggestionText(item);
      setText(row.title, text[0]);
      setText(row.detail, text[1]);
    });
    while (refs.rows.length > items.length) refs.rows.pop().node.remove();
    selectRow(refs.rows, items.length ? 0 : -1);
  }

  function selectRow(rows, index) {
    refs.selected = index;
    rows.forEach(function (row, i) {
      row.node.classList.toggle("selected", i === index);
      row.node.setAttribute("aria-selected", String(i === index));
    });
  }

  // ------------------------------------------------------------------
  // Find bar
  // ------------------------------------------------------------------

  function sendFind(forward) {
    clearTimeout(timer);
    MB.send({ cmd: "find", text: refs.input.value, forward: forward });
  }

  function renderFind(content) {
    var input = searchField("overlay.findPlaceholder", "overlay.findPlaceholder");
    input.value = content.text || "";
    input.addEventListener("input", function () {
      later(function () { sendFind(true); }, 60);
    });
    onEnter(input, function (e) { sendFind(!e.shiftKey); });

    var count = el("span", "find-count");
    count.setAttribute("aria-live", "polite");

    panel.append(
      input,
      count,
      iconButton("up", "overlay.findPrevious", function () { sendFind(false); }),
      iconButton("down", "overlay.findNext", function () { sendFind(true); }),
      iconButton("close", "overlay.close", function () { MB.send({ cmd: "findClose" }); })
    );
    refs = {
      input: input,
      selectAll: true,
      count: count,
      snapshot: function () { return { text: input.value }; },
    };
    setFindCount(content.total || 0, content.current || 0);
  }

  function setFindCount(total, position) {
    var typed = refs.input.value.length > 0;
    refs.count.classList.toggle("none", typed && total === 0);
    setText(refs.count, !typed ? ""
      : total === 0 ? MB.t("overlay.findNone")
      : MB.t("overlay.findCount", { current: position, total: total }));
  }

  // ------------------------------------------------------------------
  // Bookmark popover
  // ------------------------------------------------------------------

  function renderBookmark(content) {
    var input = textField(content.title);
    var address = textField(content.address === undefined ? content.url : content.address);
    address.maxLength = 16384;
    address.inputMode = "url";
    var error = el("p", "field-error");
    error.setAttribute("role", "alert");

    // Rust closes the panel, or says what is wrong with the address.
    function done() {
      MB.send({ cmd: "saveBookmark", url: content.url, title: input.value, address: address.value });
    }
    function refuse(text) {
      error.textContent = text;
      address.classList.toggle("invalid", !!text);
      if (text) {
        address.setAttribute("aria-invalid", "true");
        address.focus();
      } else address.removeAttribute("aria-invalid");
    }
    onEnter(input, done);
    onEnter(address, done);
    address.addEventListener("input", function () { refuse(""); });

    function labelled(key, field) {
      var label = el("label", "field-label", MB.t(key));
      label.appendChild(field);
      return label;
    }

    var actions = el("div", "actions");
    actions.append(
      button("btn ghost push", MB.t("overlay.remove"), function () {
        MB.send({ cmd: "removeBookmark", url: content.url });
        close();
      }),
      button("btn primary", MB.t("overlay.done"), done)
    );

    var body = el("div", "body");
    body.append(labelled("overlay.bookmarkName", input), labelled("overlay.bookmarkAddress", address), error, actions);
    panel.append(head(icon("star"), MB.t(content.isNew ? "overlay.bookmarkAdded" : "overlay.bookmarkEdit")), body);
    refs = {
      input: input,
      selectAll: true,
      snapshot: function () { return { title: input.value, address: address.value }; },
      refuse: refuse,
    };
  }

  // ------------------------------------------------------------------
  // Blocker & privacy shield popover
  // ------------------------------------------------------------------

  // [config flag, exception that turns it off here, text]
  var PROTECTIONS = [
    ["resistFingerprinting", "allowFingerprinting", "overlay.shieldTagFingerprint"],
    ["blockWebgl", "allowWebgl", "overlay.shieldTagWebgl"],
    ["httpsOnly", "allowHttp", "overlay.shieldTagHttps"],
    ["webrtcIpProtection", null, "overlay.shieldTagWebrtc"],
    ["stripTrackingParams", null, "overlay.shieldTagStrip"],
  ];
  var EXCEPTIONS = {
    allowFingerprinting: "overlay.shieldAllowFingerprint",
    allowWebgl: "overlay.shieldAllowWebgl",
    allowHttp: "overlay.shieldAllowHttp",
  };

  function shieldModel(content) {
    var on = content.protections || {};
    var except = content.exceptions || {};
    var m = {
      state: !content.enabled ? "off" : content.paused ? "paused" : "on",
      host: content.host || "",
      except: except,
      active: [],
      fields: [],
    };
    PROTECTIONS.forEach(function (p) {
      if (on[p[0]] && !except[p[1]]) m.active.push(MB.t(p[2]));
      if (m.host && p[1] && (on[p[0]] || except[p[1]])) m.fields.push(p[1]);
    });
    m.key = [m.state, m.host, m.fields.join()].join("|");
    // Apart from everything about this site, with a title of its own.
    m.everywhere = content.private ? "overlay.shieldAllSitesPrivate" : "overlay.shieldAllSites";
    return m;
  }

  function joinList(items) {
    try {
      return new Intl.ListFormat(language(), { type: "conjunction" }).format(items);
    } catch (_) {
      return items.join(", ");
    }
  }

  function countRow(key) {
    var row = el("div", "count-row", MB.t(key));
    var value = el("span");
    row.appendChild(value);
    return { row: row, value: value };
  }

  function renderShield(content) {
    var m = shieldModel(content);
    var on = m.state === "on";
    panel.dataset.state = m.state;
    refs = { key: m.key, status: el("p", "note"), lists: el("p", "note warn"), also: el("p", "note"), toggles: [], counts: null };
    refs.refused = { row: el("div", "refused"), text: el("p", "note") };

    var body = el("div", "body");
    body.appendChild(refs.status);
    if (on) {
      var headline = el("p", "headline");
      var requests = countRow("overlay.blockedNetwork");
      var hidden = countRow("overlay.blockedCosmetic");
      var session = countRow("overlay.shieldSession");
      var counts = el("div", "counts");
      counts.append(headline, requests.row, hidden.row, session.row);
      body.appendChild(counts);
      refs.counts = { headline: headline, requests: requests.value, hidden: hidden.value, session: session.value };
    }
    if (m.state !== "off" && m.host) {
      var actions = el("div", "actions");
      var pause = button(on ? "btn" : "btn primary", MB.t(on ? "overlay.shieldPause" : "overlay.shieldResume"), function () {
        MB.send({ cmd: "setSitePaused", paused: on });
      });
      pause.dataset.keep = "pause";
      actions.appendChild(pause);
      if (on) {
        actions.appendChild(button("btn", MB.t("overlay.reloadUnprotected"), function () {
          MB.send({ cmd: "reloadWithoutProtections" });
          close();
        }));
      }
      body.appendChild(actions);
    }
    refs.refused.row.append(refs.refused.text, button("btn", MB.t("overlay.shieldWindowOpen"), function () {
      MB.send({ cmd: "openRefusedWindow" });
    }));
    body.append(refs.refused.row, refs.lists, refs.also);
    panel.append(head(icon("shield"), MB.t("overlay.shieldTitle")), body);

    if (m.fields.length) {
      var section = el("div", "section");
      section.appendChild(el("h3", "section-title", MB.t("overlay.shieldPrivacyGroup")));
      m.fields.forEach(function (field) {
        var row = el("label", "switch-row", MB.t(EXCEPTIONS[field]));
        var input = el("input", "switch");
        input.type = "checkbox";
        input.addEventListener("change", function () {
          var msg = { cmd: "setSiteException" };
          msg[field] = input.checked;
          MB.send(msg);
        });
        row.appendChild(input);
        section.appendChild(row);
        refs.toggles.push({ field: field, input: input });
      });
      panel.appendChild(section);
    }
    var everywhere = el("div", "section");
    everywhere.appendChild(el("h3", "section-title", MB.t(m.everywhere)));
    var row = el("label", "switch-row", MB.t("overlay.shieldEverywhere"));
    refs.blocker = el("input", "switch");
    refs.blocker.type = "checkbox";
    refs.blocker.dataset.keep = "blocker";
    refs.blocker.addEventListener("change", function () {
      MB.send({ cmd: "setBlocker", enabled: refs.blocker.checked });
    });
    row.appendChild(refs.blocker);
    everywhere.appendChild(row);
    panel.appendChild(everywhere);
    panel.appendChild(foot(MB.t("overlay.shieldSettings"), function () { openPage("settings", "privacy"); }));
    patchShield(content);
  }

  function patchShield(content) {
    var m = shieldModel(content);
    if (refs.key !== m.key) return false;
    setText(refs.status, m.state === "off" ? MB.t("overlay.shieldOff")
      : MB.t(m.state === "paused" ? "overlay.shieldPaused" : "overlay.shieldOn", { host: m.host }));
    refs.refused.row.hidden = !content.refusedWindow;
    setText(refs.refused.text, content.refusedWindow ? MB.t("overlay.shieldWindow", { host: content.refusedWindow }) : "");
    refs.lists.hidden = m.state !== "on" || !content.listsMissing;
    setText(refs.lists, MB.t("overlay.shieldLists"));
    refs.also.hidden = !m.active.length;
    setText(refs.also, m.active.length ? MB.t("overlay.shieldActiveProtections", { list: joinList(m.active) }) : "");
    if (refs.counts) {
      var number = function (n) { return (Number(n) || 0).toLocaleString(language()); };
      var page = Number(content.blockedPage) || 0;
      setText(refs.counts.headline, MB.plural("overlay.shieldBlocked", page, { count: number(page) }));
      setText(refs.counts.requests, number(content.blockedNetwork));
      setText(refs.counts.hidden, number(content.blockedCosmetic));
      setText(refs.counts.session, number(content.blockedTotal));
    }
    refs.toggles.forEach(function (t) { t.input.checked = !!m.except[t.field]; });
    refs.blocker.checked = m.state !== "off";
    return true;
  }

  // ------------------------------------------------------------------
  // Downloads popover
  // ------------------------------------------------------------------

  function isActive(item) {
    return item.state === "inProgress" || item.state === "paused";
  }

  // The file is whole, but SmartScreen doesn't know it: the person decides.
  function isUnsure(item) {
    return item.state === "unsure";
  }

  // It runs in another window, which has its buttons.
  function isElsewhere(item) {
    return item.state === "elsewhere";
  }

  // The search field and the options are strips under the header: one at a
  // time, pushing the list down instead of covering it.
  function toggleStrip(name) {
    refs.strips.forEach(function (s) {
      var open = s.name === name && s.node.hidden;
      s.node.hidden = !open;
      s.button.setAttribute("aria-expanded", String(open));
      if (s.name !== "search") return;
      if (open) {
        refs.search.focus();
      } else if (refs.search.value) {
        refs.search.value = "";
        filterDownloads();
      }
    });
  }

  function filterDownloads() {
    var query = refs.search.value.trim().toLowerCase();
    var visible = 0;
    refs.rows.forEach(function (r) {
      var match = !query || r.searchText.indexOf(query) !== -1;
      r.node.hidden = !match;
      if (match) visible++;
    });
    refs.clear.hidden = !query;
    refs.list.hidden = !visible;
    refs.empty.hidden = visible > 0;
    setText(refs.empty, MB.t(query ? "overlay.downloadsNoMatch" : "overlay.downloadsEmptyRecent"));
  }

  function renderDownloads(content) {
    var searchBtn = iconButton("search", "overlay.downloadsSearch", function () { toggleStrip("search"); });
    var moreBtn = iconButton("more", "overlay.downloadsMore", function () { toggleStrip("more"); });
    searchBtn.setAttribute("aria-expanded", "false");
    moreBtn.setAttribute("aria-expanded", "false");
    panel.appendChild(head(el("span", "ship-mark small dl-logo"), MB.t("overlay.downloadsTitle"), [
      iconButton("folder", "overlay.downloadsOpenFolder", function () {
        MB.send({ cmd: "openDownloadsFolder" });
        close();
      }),
      searchBtn,
      moreBtn,
      iconButton("close", "overlay.close", close),
    ]));

    var search = searchField("overlay.downloadsSearchPlaceholder", "overlay.downloadsSearch");
    search.addEventListener("input", filterDownloads);
    var clear = iconButton("close", "overlay.clearSearch", function () {
      search.value = "";
      filterDownloads();
      search.focus();
    });
    var searchStrip = el("div", "strip search-strip");
    searchStrip.append(icon("search"), search, clear);
    searchStrip.hidden = true;

    function option(labelKey, onClick) {
      return button("row", MB.t(labelKey), function () {
        toggleStrip(null);
        onClick();
      });
    }
    var pauseAll = option("overlay.downloadsPauseAll", function () { MB.send({ cmd: "pauseAllDownloads" }); });
    var moreStrip = el("div", "strip list");
    moreStrip.append(
      pauseAll,
      option("overlay.downloadsClearFinished", function () { MB.send({ cmd: "clearDownloads" }); }),
      option("overlay.downloadsSettings", function () { openPage("settings", "downloads"); })
    );
    moreStrip.hidden = true;

    var list = el("div", "dl-list");
    var empty = el("p", "empty");
    var toast = el("div", "dl-toast");
    toast.setAttribute("role", "status");
    var footer = el("div", "dl-foot");
    footer.append(foot(MB.t("overlay.downloadsSeeAll"), function () { openPage("downloads"); }), toast);
    panel.append(searchStrip, moreStrip, list, empty, footer);

    refs = {
      strips: [
        { name: "search", node: searchStrip, button: searchBtn },
        { name: "more", node: moreStrip, button: moreBtn },
      ],
      moreBtn: moreBtn,
      search: search,
      clear: clear,
      pauseAll: pauseAll,
      list: list,
      empty: empty,
      toast: toast,
      rows: new Map(),
    };
    patchDownloads(content);
  }

  // Rows are keyed by download and state: progress only touches text, and a
  // state change rebuilds that row alone.
  function patchDownloads(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    var caret = Number(content.caretRight);
    panel.style.setProperty("--caret-right", (isFinite(caret) ? Math.round(caret) : 20) + "px");

    var old = refs.rows;
    var rows = new Map();
    var focused = null; // download whose focused button is about to go away
    items.forEach(function (item) {
      var key = item.id + ":" + item.state;
      rows.set(key, old.get(key) || downloadRow(item));
    });
    old.forEach(function (row, key) {
      if (rows.has(key)) return;
      if (row.node.contains(document.activeElement)) focused = row.id;
      row.node.remove();
    });
    var at = 0;
    rows.forEach(function (row) {
      var there = refs.list.children[at++];
      if (there !== row.node) refs.list.insertBefore(row.node, there || null);
    });
    refs.rows = rows;
    items.forEach(function (item) { patchDownloadRow(rows.get(item.id + ":" + item.state), item); });
    refs.pauseAll.disabled = !items.some(function (it) { return it.state === "inProgress" && it.canPause; });
    filterDownloads();
    if (focused !== null) {
      var target = refs.moreBtn;
      rows.forEach(function (row) {
        if (row.id === focused) target = row.node.querySelector("button:not([hidden])") || target;
      });
      target.focus();
    }
    return true;
  }

  function showToast(key) {
    setText(refs.toast, MB.t(key));
    refs.toast.classList.add("is-visible");
    later(function () { refs.toast.classList.remove("is-visible"); }, 2600);
  }

  function downloadRow(item) {
    var id = String(item.id);
    var active = isActive(item);
    var row = { id: id, openWhenDone: false };

    function command(cmd) {
      return function () { MB.send({ cmd: cmd, id: id }); };
    }
    function openFile() {
      MB.send({ cmd: "openDownload", id: id });
      close();
    }
    function toggleOpenWhenDone() {
      MB.send({ cmd: "toggleOpenWhenDone", id: id });
      showToast(row.openWhenDone ? "overlay.downloadsOpenWhenDoneCanceled" : "overlay.downloadsOpenWhenDoneToast");
    }

    row.node = el("div", "dl-item");
    row.name = el("span", "dl-name");
    var name = el("div", "dl-title");
    name.appendChild(row.name);

    // One line of facts, each in its own place: size, speed, time or action.
    row.size = el("span", "dl-size");
    var facts = el("div", "dl-facts");
    facts.appendChild(row.size);
    if (active) {
      row.badge = el("span", "badge");
      name.appendChild(row.badge);
      row.speed = el("span");
      row.time = el("span");
      facts.append(row.speed, row.time);
      name.addEventListener("dblclick", toggleOpenWhenDone);
    } else if (isUnsure(item)) {
      row.size.className = "dl-ask";
      facts = el("div", "dl-facts");
      facts.append(
        button("link-btn", MB.t("downloads.keep"), command("keepDownload")),
        button("link-btn", MB.t("downloads.discard"), command("cancelDownload"))
      );
    } else if (item.state === "completed") {
      facts.appendChild(button("link-btn", MB.t("overlay.downloadsOpenFile"), openFile));
      row.node.addEventListener("dblclick", function (e) {
        if (!e.target.closest("button")) openFile();
      });
    } else if (!isElsewhere(item)) {
      facts.appendChild(button("link-btn", MB.t("overlay.downloadsRetry"), command("retryDownload")));
    }

    var main = el("div", "dl-main");
    if (isUnsure(item)) main.appendChild(row.size);
    main.appendChild(facts);
    if (active) {
      row.fill = el("span");
      row.bar = el("div", "dl-bar");
      row.bar.appendChild(row.fill);
      row.whenDone = button("dl-when-done", null, toggleOpenWhenDone);
      row.whenDone.append(icon("check"), el("span", "", MB.t("overlay.downloadsOpenWhenDone")));
      main.append(row.bar, row.whenDone);
    }

    var actions = el("div", "dl-actions");
    if (item.state === "inProgress" && item.canPause) {
      actions.appendChild(iconButton("pause", "overlay.pause", command("pauseDownload")));
    } else if (item.state === "paused") {
      actions.appendChild(iconButton("play", "overlay.resume", command("resumeDownload")));
    } else if (item.state === "completed") {
      actions.appendChild(iconButton("folder", "overlay.downloadsShowInFolder", function () {
        MB.send({ cmd: "showDownload", id: id });
        close();
      }));
    }
    if (active) {
      actions.appendChild(iconButton("close", "overlay.cancel", command("cancelDownload")));
    } else if (!isUnsure(item) && !isElsewhere(item)) {
      actions.appendChild(iconButton("close", "overlay.downloadsRemove", MB.eachRow(command("removeDownload"))));
    }

    row.node.append(icon("file"), name, actions, main);
    return row;
  }

  function patchDownloadRow(row, item) {
    var name = item.fileName || "";
    var active = isActive(item);
    row.searchText = (name + " " + (item.url || "")).toLowerCase();
    setText(row.name, name);
    row.name.title = active ? name + "\n" + MB.t("overlay.downloadsOpenWhenDoneHint") : name;

    if (isUnsure(item)) {
      setText(row.size, MB.t("downloads.unsure"));
      return;
    }
    if (!active) {
      var reason = item.state === "failed" && typeof item.error === "string" ? item.error.trim() : "";
      var text = item.state === "completed" ? L.formatBytes(item.total || item.received)
        : item.state === "cancelled" ? MB.t("downloads.stateCancelled")
        : isElsewhere(item) ? MB.t("downloads.elsewhere")
        : reason ? MB.t("downloads.failedReason", { reason: reason })
        : MB.t("downloads.stateFailed");
      setText(row.size, text);
      row.size.title = reason;
      row.size.classList.toggle("failed", item.state === "failed");
      return;
    }

    var paused = item.state === "paused";
    var moves = !paused && L.downloadMoves(item);
    var speed = moves ? L.formatSpeed(item.speedBps) : "";
    var eta = moves ? L.formatEta(item.etaSecs) : "";
    setText(row.size, L.downloadProgress(item));
    setText(row.speed, speed);
    setText(row.time, paused ? MB.t("downloads.statePaused")
      : eta || (speed || !moves ? "" : MB.t("downloads.stateInProgress")));

    var segments = Number(item.segments) || 0;
    row.badge.hidden = segments < 2;
    if (segments > 1) setText(row.badge, MB.t("downloads.acceleratedBadge", { n: segments }));
    row.openWhenDone = !!item.openWhenDone;
    row.whenDone.hidden = !row.openWhenDone;

    var fraction = L.downloadFraction(item);
    row.bar.className = "dl-bar" + (paused ? " paused" : "") + (fraction === null ? " unknown" : "");
    row.fill.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
  }

  // ------------------------------------------------------------------
  // Tab Search popover
  // ------------------------------------------------------------------

  function stateIcon(name, titleKey) {
    var s = el("span", "state-icon");
    setLabel(s, MB.t(titleKey));
    s.setAttribute("role", "img");
    s.appendChild(icon(name));
    return s;
  }

  function tabRow(item, lead, detail, activate) {
    var node = el("div", "row");
    node.id = "ts-" + refs.rows.length;
    node.title = item.url || "";
    node.setAttribute("role", "option");
    node.append(
      lead,
      el("span", "row-title", item.title || displayUrl(item.url) || MB.t("chrome.untitled")),
      detail
    );
    node.addEventListener("click", function () {
      activate();
      close();
    });
    refs.rows.push({ node: node, activate: activate });
    refs.results.appendChild(node);
    return node;
  }

  function patchTabSearch(content) {
    var query = typeof content.query === "string" ? content.query : "";
    // The field belongs to the user while they are typing in it.
    if (document.activeElement !== refs.input && refs.input.value !== query) refs.input.value = query;

    // Hosts keep the list calm; a search shows the part of the address it matched.
    function address(url) {
      return el("span", "row-detail", (!query && !MB.isInternal(url) && MB.hostOf(url)) || displayUrl(url));
    }
    var open = Array.isArray(content.open) ? content.open : [];
    var closed = Array.isArray(content.closed) ? content.closed : [];
    refs.rows = [];
    refs.results.textContent = "";

    open.forEach(function (tab) {
      var lead = MB.isInternal(tab.url)
        ? siteIcon(null, icon("diamond"))
        : siteIcon(tab.favicon, monogram(tab.title, tab.url));
      var detail = tab.active ? el("span", "row-detail is-active", MB.t("overlay.hoverActive")) : address(tab.url);
      var node = tabRow(tab, lead, detail, function () { MB.send({ cmd: "activateTab", id: tab.id }); });
      if (tab.sleeping) node.classList.add("sleeping");
      if (tab.groupName || tab.groupColor) node.insertBefore(groupLabel(tab), detail);
      if (tab.sleeping) node.appendChild(stateIcon("moon", "chrome.sleepingTab"));
      if (tab.muted) node.appendChild(stateIcon("muted", "chrome.muted"));
      else if (tab.playingAudio) node.appendChild(stateIcon("audio", "chrome.playingAudio"));
      var closeBtn = iconButton("close", "chrome.closeTab", function (e) {
        e.stopPropagation();
        MB.send({ cmd: "closeTab", id: tab.id });
      });
      closeBtn.title += " (Delete)";
      closeBtn.tabIndex = -1;
      closeBtn.addEventListener("mousedown", function (e) { e.preventDefault(); }); // keep typing focus
      node.appendChild(closeBtn);
      node.setAttribute("aria-keyshortcuts", "Delete");
      refs.rows[refs.rows.length - 1].remove = function () { MB.send({ cmd: "closeTab", id: tab.id }); };
    });

    if (closed.length) refs.results.appendChild(el("h3", "section-title", MB.t("overlay.tabSearchClosed")));
    closed.forEach(function (tab) {
      tabRow(tab, siteIcon(null, icon("clock")), address(tab.url), function () {
        MB.send({ cmd: "reopenClosedAt", index: tab.index });
      });
    });

    if (!refs.rows.length) refs.results.appendChild(el("p", "empty", MB.t("overlay.tabSearchEmpty")));
    var keep = refs.query === query && refs.selected >= 0 ? refs.selected : 0;
    refs.query = query;
    selectTab(Math.min(keep, refs.rows.length - 1), false);
    return true;
  }

  function selectTab(index, scroll) {
    selectRow(refs.rows, index);
    var row = refs.rows[index];
    refs.input.setAttribute("aria-activedescendant", row ? row.node.id : "");
    if (row && scroll) row.node.scrollIntoView({ block: "nearest" });
  }

  function renderTabSearch(content) {
    var input = searchField("overlay.tabSearchPlaceholder", "overlay.tabSearchTitle");
    input.value = typeof content.query === "string" ? content.query : "";
    input.setAttribute("role", "combobox");
    input.setAttribute("aria-expanded", "true");
    input.setAttribute("aria-controls", "ts-results");
    input.addEventListener("input", function () {
      later(function () { MB.send({ cmd: "searchTabs", query: input.value }); }, 60);
    });
    var strip = el("div", "strip search-strip");
    strip.append(icon("search"), input);

    var results = el("div", "list ts-results");
    results.id = "ts-results";
    results.setAttribute("role", "listbox");
    results.setAttribute("aria-label", MB.t("overlay.tabSearchTitle"));
    panel.append(strip, results);

    refs = {
      input: input,
      results: results,
      rows: [],
      selected: -1,
      query: null,
      snapshot: function () { return { query: input.value }; },
    };
    patchTabSearch(content);
  }

  // ------------------------------------------------------------------
  // Tab Hover Card
  // ------------------------------------------------------------------

  function renderHoverCard(content) {
    refs = {
      id: content.id,
      picture: el("div", "hc-picture"),
      title: el("div", "hc-title"),
      address: el("div", "hc-address"),
      meta: el("div", "hc-meta"),
    };
    panel.append(refs.picture, refs.title, refs.address, refs.meta);
    patchHoverCard(content);
  }

  // The memory and the picture come a moment after the card: only what changed is drawn again.
  function patchHoverCard(content) {
    if (refs.id !== content.id) return false;
    var url = displayUrl(content.url);

    var shows = typeof content.picture === "string";
    refs.picture.hidden = !shows;
    if (shows && refs.shown !== content.picture) {
      refs.shown = content.picture;
      if (content.picture) {
        var picture = el("img");
        picture.alt = "";
        picture.src = content.picture;
        refs.picture.replaceChildren(picture);
      } else {
        var mark = MB.isInternal(content.url) ? el("span", "ship-mark") : monogram(content.title, content.url);
        refs.picture.replaceChildren(siteIcon(content.favicon, mark));
      }
    }

    refs.title.textContent = content.title || url || MB.t("chrome.untitled");

    refs.address.hidden = !url;
    refs.address.replaceChildren();
    if (url) {
      if (content.security === "secure") refs.address.appendChild(icon("lock"));
      if (content.security === "insecure") {
        refs.address.classList.add("is-insecure");
        refs.address.appendChild(icon("warning"));
      }
      var host = MB.isInternal(content.url) ? "" : MB.hostOf(content.url);
      var line = el("span", "hc-line", host || url);
      if (host && url.indexOf(host) === 0) line.appendChild(el("span", "hc-path", url.slice(host.length)));
      refs.address.appendChild(line);
    }

    var sleeping = content.state === "sleeping";
    var memory = content.memory;
    refs.meta.replaceChildren();
    if (sleeping) refs.meta.appendChild(icon("moon"));
    else if (content.muted || content.audio) refs.meta.appendChild(icon(content.muted ? "muted" : "audio"));
    refs.meta.appendChild(el("span", "hc-line", MB.t(
      sleeping ? (memory ? "overlay.hoverSleepingFreed" : "overlay.hoverSleeping")
        : content.muted ? "overlay.hoverMuted"
        : content.state === "active" ? "overlay.hoverActive" : "overlay.hoverBackground")));
    if (memory && !sleeping) {
      var known = memory.is === "known";
      refs.meta.appendChild(el("span", known ? "hc-memory" : "hc-memory is-text",
        known ? MB.t(memory.shared ? "overlay.hoverMemoryShared" : "overlay.hoverMemory", { mb: Math.max(1, Math.round(memory.mb)) })
          : memory.is === "none" ? MB.t("overlay.hoverMemoryNone")
          : memory.is === "unknown" ? MB.t("overlay.hoverMemoryUnknown") : "…"));
    }
    if (content.groupName || content.groupColor) refs.meta.appendChild(groupLabel(content));
    report();
  }

  // ------------------------------------------------------------------
  // Context menus
  // ------------------------------------------------------------------

  // Close-other and ungroup rows stay bare: a column of repeated glyphs says nothing.
  var STAYS = ["bookmarksMenu", "mainBookmarks", "mainMenu", "zoomIn", "zoomOut", "zoomReset"];
  var lines = 0;

  var ACTION_ICONS = {
    newTabRight: "plus",
    newTab: "plus",
    groupNewTab: "plus",
    addToNewGroup: "folder",
    openInSplit: "split",
    openLinkSplit: "split",
    moveToNewWindow: "external",
    reloadTab: "reload",
    reload: "reload",
    toggleMute: "muted",
    togglePin: "pin",
    sleepTab: "moon",
    duplicateTab: "copy",
    bookmarkTab: "star",
    editBookmark: "edit",
    removeBookmark: "trash",
    copyUrl: "link",
    copyLink: "link",
    copyImage: "copy",
    copyImageUrl: "link",
    closeTab: "close",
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
    saveSnapshot: "rewind",
    workspaces: "tabs",
    profiles: "person",
    webApps: "window",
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

  function menuIcon(item) {
    if (item.page) return siteIcon(item.favicon, monogram(item.label, item.page));
    var slot = el("span", "menu-icon");
    if (item.image) {
      var img = new Image();
      img.alt = "";
      img.src = item.image;
      slot.appendChild(img);
      return slot;
    }
    var name = ICONS[item.icon] ? item.icon : ACTION_ICONS[item.action];
    if (item.color) slot.appendChild(colorDot(item.color));
    else if (!name && item.submenu && item.submenu[0]) name = item.submenu[0].action === "groupColor" ? "palette" : "folder";
    if (name && !item.color) slot.appendChild(icon(name));
    return slot;
  }

  // Colour names arrive in English; the swatches carry their id as the value.
  function menuLabel(item) {
    if (item.action === "groupColor" && item.value) {
      var key = "overlay.colors." + item.value;
      var name = MB.t(key);
      if (name !== key) return name;
    }
    return item.label || (item.page ? displayUrl(item.page) : "");
  }

  // A row of the main menu with more than one button in it: they are one line for the arrow keys.
  function lineButton(cls, item, parent, line) {
    var b = button("menu-item " + cls);
    b.tabIndex = -1;
    b.setAttribute("role", "menuitem");
    if (item.disabled) b.setAttribute("aria-disabled", "true");
    b.entry = { item: item, row: b, parent: parent, line: line };
    return b.entry;
  }

  function actionsLine(container, item, parent, entries) {
    var line = el("div", "menu-actions");
    var id = ++lines;
    item.items.forEach(function (one) {
      var entry = lineButton("menu-action", one, parent, id);
      entry.row.append(menuIcon(one), el("span", "menu-label", one.label));
      if (one.shortcut) entry.row.title = one.label + " (" + one.shortcut + ")";
      line.appendChild(entry.row);
      entries.push(entry);
    });
    container.appendChild(line);
  }

  function zoomLine(container, item, parent, entries) {
    var line = el("div", "menu-zoom");
    var id = ++lines;
    line.append(el("span", "menu-zoom-label", item.label));
    var add = function (cls, action, label, content) {
      var entry = lineButton(cls, { action: action, disabled: item.disabled, label: label }, parent, id);
      entry.row.title = label;
      entry.row.setAttribute("aria-label", label);
      entry.row.appendChild(content);
      line.appendChild(entry.row);
      entries.push(entry);
      return entry.row;
    };
    add("zoom-step", "zoomOut", item.out, icon("minus"));
    var value = el("span", "menu-zoom-value", item.value);
    var reset = add("zoom-value", "zoomReset", item.reset, value);
    reset.setAttribute("aria-label", item.reset + ": " + item.value);
    add("zoom-step", "zoomIn", item["in"], icon("plus"));
    add("zoom-full", "toggle-fullscreen", item.full, icon("expand"));
    refs.zoom = { value: value, button: reset, reset: item.reset };
    container.appendChild(line);
  }

  // Fill `container` with rows for `items`; returns the entries for the keyboard.
  function buildMenu(container, items, parent) {
    var entries = [];
    items.forEach(function (item) {
      if (item && item.type === "actions") return actionsLine(container, item, parent, entries);
      if (item && item.type === "zoom") return zoomLine(container, item, parent, entries);
      if (!item || item.type === "separator") {
        var sep = el("div", "menu-sep");
        sep.setAttribute("role", "separator");
        container.appendChild(sep);
        return;
      }
      var row = button("row menu-item" + (item.danger ? " is-danger" : "") + (item.page ? " is-page" : ""));
      if (item.page) row.title = item.page;
      row.tabIndex = -1;
      row.setAttribute("role", typeof item.checked === "boolean" ? "menuitemcheckbox" : "menuitem");
      if (typeof item.checked === "boolean") row.setAttribute("aria-checked", String(item.checked));
      if (item.disabled) row.setAttribute("aria-disabled", "true");
      row.append(menuIcon(item), el("span", "menu-label", menuLabel(item)));
      if (item.submenu) {
        row.setAttribute("aria-haspopup", "menu");
        row.setAttribute("aria-expanded", "false");
        row.appendChild(icon("chevron"));
      } else if (item.drill) {
        row.setAttribute("aria-haspopup", "menu");
        if (item.shortcut) row.appendChild(el("span", "menu-shortcut", item.shortcut));
        row.appendChild(icon("chevron"));
      } else if (item.action === "bookmarksMenu" && item.icon === "folder") {
        row.appendChild(icon("chevron"));
      } else if (item.shortcut) {
        row.appendChild(el("span", "menu-shortcut", item.shortcut));
      } else if (item.pinned) {
        row.setAttribute("aria-label", item.label + ": " + MB.t("extensions.pinned"));
        row.title = MB.t("extensions.pinned");
        var pin = icon("pin");
        pin.classList.add("pinned");
        row.appendChild(pin);
      }
      container.appendChild(row);
      row.entry = { item: item, row: row, parent: parent, line: ++lines };
      entries.push(row.entry);
    });
    return entries;
  }

  function renderContextMenu(content) {
    panel.setAttribute("role", "menu");
    refs = { entries: [], focus: null, subs: [], asked: null, acted: false, zoom: null };
    refs.entries = buildMenu(panel, Array.isArray(content.items) ? content.items : [], null);
    if (content.focusFirst) focusEntry(refs.entries.find(function (e) { return !e.item.disabled; }) || null);
  }

  // The page was zoomed from the menu, which stays open.
  function menuZoom(percent) {
    if (!isMenuOpen() || !refs.zoom) return;
    refs.zoom.value.textContent = percent;
    refs.zoom.button.setAttribute("aria-label", refs.zoom.reset + ": " + percent);
  }

  // Every row on screen, top to bottom, open submenus included.
  function menuEntries() {
    var list = refs.entries.slice();
    refs.subs.forEach(function (sub) {
      list.splice.apply(list, [list.indexOf(sub.parent) + 1, 0].concat(sub.entries));
    });
    return list;
  }

  function submenuOf(entry) {
    return refs.subs.find(function (sub) { return sub.parent === entry; });
  }

  function entryAt(target) {
    var row = target.closest && target.closest(".menu-item");
    return row ? row.entry : null;
  }

  function focusEntry(entry, scroll) {
    if (refs.focus === entry) return;
    if (refs.focus) refs.focus.row.classList.remove("selected");
    refs.focus = entry;
    if (!entry) return;
    entry.row.classList.add("selected");
    entry.row.focus({ preventScroll: true });
    if (scroll) entry.row.scrollIntoView({ block: "nearest" });
  }

  // `step`: 1 or -1 from the focused line; "first" / "last" jump to an end. With `each`, every button of
  // a line counts, as for Tab.
  function moveMenu(step, each) {
    var list = menuEntries().filter(function (e) { return !e.item.disabled; });
    if (!each) {
      list = list.filter(function (e, i) {
        if (refs.focus && e.line === refs.focus.line) return e === refs.focus;
        return !i || list[i - 1].line !== e.line;
      });
    }
    if (!list.length) return;
    var at = list.indexOf(refs.focus);
    var next = step === "first" ? 0
      : step === "last" ? list.length - 1
      : at < 0 ? (step > 0 ? 0 : list.length - 1)
      : (at + step + list.length) % list.length;
    focusEntry(list[next], true);
  }

  // Left and right, among the buttons of one line. False when the focused one is alone in its line.
  function moveInLine(step) {
    var line = refs.focus && menuEntries().filter(function (e) { return e.line === refs.focus.line && !e.item.disabled; });
    if (!line || line.length < 2) return false;
    focusEntry(line[(line.indexOf(refs.focus) + step + line.length) % line.length]);
    return true;
  }

  // The innermost one.
  function closeSubmenu() {
    var sub = refs.subs.pop();
    if (!sub) return;
    if (refs.focus && refs.focus.parent === sub.parent) focusEntry(sub.parent);
    sub.node.remove();
    sub.parent.row.setAttribute("aria-expanded", "false");
  }

  function foldSubmenu(entry) {
    while (submenuOf(entry)) closeSubmenu();
  }

  // Submenus unfold in place, under their row. `items`: what can be done with a bookmark or a folder.
  function openSubmenu(entry, byHover, items) {
    var sub = submenuOf(entry);
    if (!sub) {
      while (refs.subs.length && refs.subs[refs.subs.length - 1].parent !== entry.parent) closeSubmenu();
      var node = el("div", "submenu");
      node.setAttribute("role", "menu");
      node.setAttribute("aria-label", menuLabel(entry.item));
      sub = { node: node, parent: entry, entries: buildMenu(node, items || entry.item.submenu, entry) };
      refs.subs.push(sub);
      entry.row.after(node);
      entry.row.setAttribute("aria-expanded", "true");
    }
    sub.byHover = byHover;
  }

  // Rust sends them for the row that was asked about last, unless the menu is another one by now.
  function showOptions(items) {
    var entry = isMenuOpen() && refs.asked;
    if (!entry) return;
    refs.asked = null;
    openSubmenu(entry, false, items);
    submenuOf(entry).node.scrollIntoView({ block: "nearest" });
  }

  function enterSubmenu(entry) {
    openSubmenu(entry, false);
    var first = submenuOf(entry).entries.find(function (e) { return !e.item.disabled; });
    if (first) focusEntry(first, true);
  }

  // A bookmark (`page`) opens as one on the bar does.
  function runEntry(entry, e) {
    var item = entry.item;
    if (item.disabled || !(item.action || item.page)) return;
    if (item.confirm && !entry.armed) {
      entry.armed = true;
      entry.row.querySelector(".menu-label").textContent = item.confirm;
      return;
    }
    // These show something else in this menu.
    if (STAYS.indexOf(item.action) < 0) refs.acted = true;
    if (item.page) {
      if (e && (e.button === 1 || e.ctrlKey || e.metaKey)) MB.send({ cmd: "contextMenuAction", action: "openLinkNewTab", url: item.page });
      else MB.send({ cmd: "navigate", input: item.page });
      return;
    }
    MB.send({
      cmd: "contextMenuAction",
      action: item.action === "toggle-fullscreen" ? "command" : item.action,
      tabId: item.tabId != null ? item.tabId : null,
      groupId: item.groupId != null ? item.groupId : null,
      value: item.action === "toggle-fullscreen" ? item.action : item.value != null ? item.value : null,
      url: item.url != null ? item.url : null,
    });
  }

  function isMenuOpen() {
    return current && refs && current.panel === "contextMenu";
  }

  // mousemove, not mouseover: rows that slide under a still pointer while the
  // keyboard is in use must not take the highlight.
  panel.addEventListener("mousemove", function (e) {
    if (!isMenuOpen()) return;
    var entry = entryAt(e.target);
    if (entry && entry.item.disabled) entry = null;
    if (entry === refs.focus) return;
    clearTimeout(timer);
    focusEntry(entry || null);
    // Resting on a submenu row opens it. It never closes on its own: that
    // would move the rows below while the pointer is on its way to them.
    if (entry && entry.item.submenu) later(function () { openSubmenu(entry, true); }, 180);
  });

  panel.addEventListener("mouseleave", function () {
    if (!isMenuOpen()) return;
    clearTimeout(timer);
    focusEntry(null);
  });

  panel.addEventListener("click", function (e) {
    if (!isMenuOpen()) return;
    var entry = entryAt(e.target);
    if (!entry || entry.item.disabled) return;
    clearTimeout(timer);
    var sub = submenuOf(entry);
    if (!entry.item.submenu) runEntry(entry, e);
    else if (sub && !sub.byHover) foldSubmenu(entry);
    else openSubmenu(entry, false);
  });

  // In a list that scrolls, Chromium begins to scroll with the pointer here and never sends the click.
  panel.addEventListener("mousedown", function (e) {
    var entry = isMenuOpen() && e.button === 1 && entryAt(e.target);
    if (entry && entry.item.page) e.preventDefault();
  });

  panel.addEventListener("auxclick", function (e) {
    var entry = isMenuOpen() && e.button === 1 && entryAt(e.target);
    if (entry && entry.item.page) runEntry(entry, e);
  });

  // What can be done with a bookmark or a folder unfolds under it, and the list stays.
  panel.addEventListener("contextmenu", function (e) {
    var entry = isMenuOpen() && entryAt(e.target);
    if (!entry) return;
    var item = entry.item;
    if (!item.page && !(item.action === "bookmarksMenu" && item.icon === "folder")) return;
    clearTimeout(timer);
    if (submenuOf(entry)) return foldSubmenu(entry);
    refs.asked = entry;
    if (item.page) MB.send({ cmd: "contextMenuAction", action: "bookmarkOptions", url: item.page });
    else MB.send({ cmd: "contextMenuAction", action: "folderOptions", value: item.value });
  });

  // Returns true when the key belonged to the menu.
  function menuKey(e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return false;
    var entry = refs.focus;
    switch (MB.isTab(e) ? "Tab" : e.key) {
      case "ArrowDown": moveMenu(1); break;
      case "ArrowUp": moveMenu(-1); break;
      case "Tab": moveMenu(e.shiftKey ? -1 : 1, true); break;
      case "Home": moveMenu("first"); break;
      case "End": moveMenu("last"); break;
      case "ArrowRight":
        if (moveInLine(1)) break;
        if (entry && entry.item.submenu) enterSubmenu(entry);
        else if (entry && (entry.item.drill || entry.item.action === "bookmarksMenu" && entry.item.icon === "folder")) {
          runEntry(entry);
        }
        break;
      case "ArrowLeft":
        if (moveInLine(-1)) break;
        if (refs.subs.length) closeSubmenu();
        else if (refs.entries[0] && refs.entries[0].item.icon === "back") runEntry(refs.entries[0]);
        break;
      case "Enter":
      case " ":
        if (entry && entry.item.submenu) enterSubmenu(entry);
        else if (entry) runEntry(entry);
        break;
      case "Escape":
        if (refs.subs.length) closeSubmenu();
        else close();
        break;
      default: return false;
    }
    return true;
  }

  // ------------------------------------------------------------------
  // Login save / update and autofill popups
  // ------------------------------------------------------------------

  function renderPasswordPrompt(content) {
    var isUpdate = !!content.isUpdate;

    function act(action, extra) {
      MB.send(Object.assign({ cmd: "passwordPromptAction", action: action, origin: content.origin || "" }, extra));
      close();
    }
    function save() { act("save", { username: user.value, password: pass.value }); }

    var user = labelled("loginPopup.usernameLabel", textField(content.username));
    var pass = labelled("loginPopup.passwordLabel", secretField(content.password));
    onEnter(user, save);
    onEnter(pass, save);
    ask({
      glyph: icon("key"),
      title: MB.t(isUpdate ? "loginPopup.updateTitle" : "loginPopup.saveTitle", { host: content.host || "" }),
      content: [user.label, pass.label],
      answers: [
        { label: MB.t("loginPopup.neverSite"), kind: "ghost push", run: function () { act("never"); } },
        { label: MB.t("loginPopup.notNow"), run: function () { act("notNow"); } },
        { label: MB.t(isUpdate ? "loginPopup.update" : "loginPopup.save"), kind: "primary", run: save },
      ],
    });
    // The keyboard stays with the page, unless the name is missing. Escape is "Not now".
    refs.input = user.value ? null : user;
    refs.no = function () { act("notNow"); };
    refs.snapshot = function () { return { username: user.value, password: pass.value }; };
  }

  // The window has several tabs, and the person wants to be asked before it closes.
  function renderCloseQuestion(content) {
    var stop = switchRow("overlay.dontAskAgain", content.stop);
    ask({
      glyph: icon("tabs"),
      title: MB.plural("overlay.closeTabs", Number(content.tabs) || 0),
      content: [content.comeBack && MB.t("overlay.closeTabsBack"), content.canStopAsking && stop.row],
      answers: [
        { label: MB.t("overlay.cancel"), kind: "primary", run: close },
        { label: MB.t("overlay.closeWindow"), run: function () { MB.send({ cmd: "closeWindowNow", askAgain: !stop.input.checked }); } },
      ],
    });
    refs.snapshot = function () { return { stop: stop.input.checked }; };
  }

  // ------------------------------------------------------------------
  // What a site asks (`src/prompts.rs`)
  // ------------------------------------------------------------------

  var RIGHT_ICONS = {
    location: "place", camera: "camera", microphone: "microphone", cameraAndMicrophone: "camera", notifications: "bell",
    clipboard: "paste", midi: "keys", screens: "window", fonts: "letter", files: "file", downloads: "download",
  };

  // A page may show this right where the person is about to click or type: for this long no answer counts.
  var UNREADY = 500;

  function renderPrompt(content) {
    var kind = content.kind, isMail = content.scheme === "mailto";
    var vars = { site: content.site, scheme: content.scheme || "", name: content.message || "" };
    var t = function (key) { return MB.t("permissions." + key, vars); };
    var d = function (key) { return MB.t("dialogs." + key, vars); };
    var isRight = kind === "right" || kind === "handler" || kind === "outside";
    var row = null, given = false;

    function answer(yes, more, now) {
      if (given || ((isRight || kind === "extension") && !now && Date.now() - shownAt < UNREADY)) return;
      given = true;
      var on = !!row && row.input.checked;
      MB.send(Object.assign({ cmd: "promptAnswer", id: content.id, yes: yes, remember: isRight && on, stop: !isRight && on }, more));
    }
    var no = { run: function () { answer(false); } };
    var yes = { run: function () { answer(true); } };

    if (isRight) {
      var isHandler = kind === "handler", key = kind === "right" ? content.right : isMail ? kind + "Mail" : kind;
      var parts = [t("about." + (kind === "right" ? content.right : kind))];
      if (kind === "outside") parts.push(el("p", "said address", content.message));
      var until = el("p", "note quiet");
      if (content.remember) {
        row = switchRow(isHandler ? "overlay.dontAskAgain" : "permissions.remember", content.on);
        row.input.addEventListener("change", reach);
        parts.push(row.row);
      }
      // The texts say how long the answer counts.
      function reach() {
        var on = !!row && row.input.checked;
        until.textContent = t(on ? "kept" : "untilLeave");
        until.hidden = isHandler;
        refs.buttons[0].textContent = t(isHandler ? "allow" : on ? "allowAlways" : "allowNow");
        refs.buttons[1].textContent = t(on ? "blockAlways" : "block");
        report();
      }
      yes.label = no.label = "";
      no.kind = "primary";
      no.first = true;
      ask({
        glyph: icon(kind === "right" ? RIGHT_ICONS[content.right] : isMail ? "mail" : "external"),
        title: t(key), content: parts.concat(until), answers: [yes, no],
      });
      reach();
    } else if (kind === "extension") {
      var e = function (key) { return MB.t("extensions." + key, { name: content.site }); };
      var isMore = content.may.length > 0;
      no = { label: e(isMore ? "deny" : "cancel"), kind: "primary", first: true, run: no.run };
      yes = { label: e(isMore ? "allow" : "remove"), run: yes.run };
      ask({
        glyph: extensionIcon(content.icon),
        title: e(isMore ? "wants" : "leaves"),
        content: isMore
          ? [el("p", "note quiet", e("from." + content.source)), e("wantsTo"), rightsList(content.may), el("p", "note quiet", e("restarts"))]
          : [e(content.byStore ? "leavesStore" : "leavesText")],
        answers: [yes, no],
      });
    } else if (kind === "codecs") {
      yes = { label: d("ok"), kind: "primary", first: true, run: yes.run };
      var v = function (key, more) { return MB.t("videos." + key, more); };
      var copy = { label: v("copy"), run: function () {
        MB.send({ cmd: "copyVideoCommand" });
        refs.buttons[0].textContent = v("copied");
      } };
      ask({
        glyph: icon("warning"), title: d("codecs"),
        content: [
          v("text", { system: content.system || v("thisSystem"), packages: content.packages.join(", ") }),
          v(content.command ? "run" : "noCommand"),
          content.command && el("code", "said command", content.command),
        ],
        answers: content.command ? [copy, yes] : [yes],
      });
    } else if (kind === "leave") {
      no = { label: d("stay"), kind: "primary", run: no.run };
      yes = { label: d("leaveNow"), run: yes.run };
      ask({ glyph: icon("warning"), title: d("leave"), content: [d("leaveText")], answers: [no, yes] });
    } else if (kind === "signIn") {
      var user = labelled("loginPopup.usernameLabel", textField(content.username));
      var pass = labelled("loginPopup.passwordLabel", secretField(content.password));
      yes = { label: d("signInNow"), kind: "primary", run: function () { answer(true, { text: user.value, password: pass.value }); } };
      onEnter(user, yes.run);
      onEnter(pass, yes.run);
      ask({
        glyph: icon("key"), title: d("signIn"),
        content: [content.insecure && el("p", "note warn", d("signInOpen")), content.message && d("realm"), user.label, pass.label],
        answers: [{ label: d("cancel"), run: no.run }, yes],
      });
      refs.input = user.value && !pass.value ? pass : user;
      refs.snapshot = function () { return { username: user.value, password: pass.value }; };
    } else {
      var said = content.message ? el("p", "said", content.message) : null;
      var input = kind === "input" ? textField(content.text) : null;
      // As in every browser: "OK" answers with Enter.
      yes = { label: d("ok"), kind: "primary", first: true, run: function () { answer(true, input ? { text: input.value } : null); } };
      if (input) {
        input.setAttribute("aria-label", d("answer"));
        onEnter(input, yes.run);
      }
      if (content.canStop) row = switchRow("dialogs.stop", content.on);
      ask({
        glyph: icon("message"), title: d("from"), content: [said, input, row && row.row],
        answers: kind === "message" ? [yes] : [{ label: d("cancel"), run: no.run }, yes],
        focus: input,
      });
      refs.selectAll = !!input;
      if (said && said.scrollHeight > said.clientHeight) said.tabIndex = 0;
      refs.snapshot = function () { return Object.assign({ on: !!row && row.input.checked }, input && { text: input.value }); };
    }
    refs.no = function () { answer(false, null, true); };
    if (isRight) refs.snapshot = function () { return { on: !!row && row.input.checked }; };
  }

  function renderPasswordAutofill(content) {
    var entries = Array.isArray(content.entries) ? content.entries : [];
    var act = function (action, extra) {
      MB.send(Object.assign({ cmd: "passwordPromptAction", action: action, origin: content.origin || "" }, extra));
    };
    panel.append(
      head(icon("key"), MB.t("loginPopup.autofillTitle", { host: content.host || "" }), [
        iconButton("close", "overlay.close", close),
      ]),
      el("p", "note", MB.t(entries.length ? "loginPopup.autofillHint" : "loginPopup.noSaved"))
    );

    refs = { rows: [] };
    if (entries.length) {
      var list = el("div", "list accounts");
      entries.forEach(function (entry) {
        var row = button("row", null, function () {
          act("fill", { entryId: entry.id });
          close();
        });
        row.append(icon("user"), el("span", "row-title", entry.username || content.host || ""));
        list.appendChild(row);
        refs.rows.push(row);
      });
      panel.appendChild(list);
    }
    panel.appendChild(foot(MB.t("loginPopup.manageVault"), function () {
      act("manage");
      current = null;
      MB.send({ cmd: "closeOverlay", focus: false });
    }));
  }

  // ------------------------------------------------------------------
  // Rendering
  // ------------------------------------------------------------------

  var PANELS = {
    suggestions: { render: renderSuggestions, patch: patchSuggestions },
    find: { render: renderFind },
    bookmark: { render: renderBookmark },
    shield: { render: renderShield, patch: patchShield, fade: true },
    downloads: { render: renderDownloads, patch: patchDownloads, fade: true },
    tabSearch: { render: renderTabSearch, patch: patchTabSearch },
    hoverCard: { render: renderHoverCard, patch: patchHoverCard },
    contextMenu: { render: renderContextMenu },
    passwordPrompt: { render: renderPasswordPrompt, fade: true },
    passwordAutofill: { render: renderPasswordAutofill, fade: true },
    closeQuestion: { render: renderCloseQuestion, fade: true },
    prompt: { render: renderPrompt, fade: true },
    timeMachine: { render: renderTimeMachine, fade: true },
    workspaces: { render: renderWorkspaces, fade: true },
    profiles: { render: renderProfiles, fade: true },
    webApps: { render: renderWebApps, fade: true },
    extensions: { render: renderExtensions, patch: patchExtensions, fade: true },
  };

  // ------------------------------------------------------------------
  // Time Machine
  // ------------------------------------------------------------------

  function askMachine(ask) { MB.send({ cmd: "timeMachine", n: 0, ask: ask }); }

  function snapshotTime(seconds) {
    var at = new Date(seconds * 1000), now = new Date();
    var lang = MB.meta.language || "en";
    var time = at.toLocaleTimeString(lang, { hour: "numeric", minute: "2-digit" });
    if (at.toDateString() === now.toDateString()) return time;
    var opts = { day: "numeric", month: "short" };
    if (at.getFullYear() !== now.getFullYear()) opts.year = "numeric";
    return at.toLocaleDateString(lang, opts) + ", " + time;
  }

  // "+14 −3", as on the page.
  function snapshotDelta(d) {
    var box = el("span", "delta");
    if (!d) box.textContent = MB.t("machine.first");
    else {
      if (d.added) box.appendChild(el("span", "plus", "+" + d.added));
      if (d.removed) box.appendChild(el("span", "minus", "−" + d.removed));
    }
    return box;
  }

  // The panel of the button. `brief`: only how the saving went, after the keys or the menu.
  function renderTimeMachine(content) {
    refs = {};
    var last = Array.isArray(content.last) ? content.last : [];
    var state = content.state || "";
    var saved = content.saved || null;
    var refused = state.indexOf("refused") === 0;
    var off = state === "off";
    function turnOn() {
      return button(off && content.brief ? "btn ghost" : "btn primary", MB.t("machine.turnOn"), function () {
        MB.send({ cmd: "openPage", page: "settings", section: "timemachine" });
        close();
      });
    }

    if (content.brief) {
      var line = el("div", "machine-line");
      line.dataset.state = state;
      line.append(icon(state === "saved" || state === "same" ? "check" : state === "saving" ? "rewind" : "warning"),
        el("span", "", MB.t("machine." + (state || "saving"))));
      if (off) line.appendChild(turnOn());
      if (saved) {
        line.appendChild(button("btn ghost", MB.t("machine.view"), function () {
          askMachine({ what: "show", id: saved.id, compare: false });
          close();
        }));
      }
      panel.appendChild(line);
      return;
    }

    var body = el("div", "body");
    if (content.host && !off) {
      var save = button("btn primary", MB.t(state === "saving" ? "machine.saving" : "machine.saveNow"), function () { askMachine({ what: "saveTab" }); });
      save.disabled = state === "saving" || refused;
      save.dataset.keep = "save";
      body.appendChild(save);
    }
    if (state && state !== "saving") {
      var note = el("p", "note", MB.t("machine." + state));
      note.setAttribute("role", "status");
      body.appendChild(note);
    }
    if (off) body.appendChild(turnOn());
    if (last.length) {
      body.appendChild(el("h3", "section-title", MB.t("machine.last")));
      var list = el("div", "snapshots");
      last.forEach(function (s) {
        var row = button("snapshot", null, function () {
          askMachine({ what: "show", id: s.id, compare: false });
          close();
        });
        row.append(el("span", "when", snapshotTime(s.takenAt)), snapshotDelta(s.delta), el("span", "hash", "#" + s.hash.slice(0, 6)));
        row.title = s.note || s.title || s.url;
        list.appendChild(row);
      });
      body.appendChild(list);
      body.appendChild(button("btn", MB.t("machine.compareLast"), function () {
        askMachine({ what: "show", id: last[0].id, compare: true });
        close();
      }));
    } else if (content.host && !state) {
      body.appendChild(el("p", "note", MB.t("machine.none")));
    } else if (!content.host && !off) {
      body.appendChild(el("p", "note", MB.t("machine.refusedNotWeb")));
    }
    panel.append(head(icon("rewind"), MB.t("machine.panelTitle")), body);
    panel.appendChild(foot(MB.t("machine.open"), function () {
      if (last.length) askMachine({ what: "show", id: null, compare: false });
      else MB.send({ cmd: "openPage", page: "timeMachine" });
      close();
    }));
  }

  // ------------------------------------------------------------------
  // Workspaces
  // ------------------------------------------------------------------

  function renderWorkspaces(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    function act(what, name) { MB.send({ cmd: "workspace", act: what, name: name }); }
    function known(name) {
      return items.some(function (w) { return w.name.toLowerCase() === name.trim().toLowerCase(); });
    }

    var input = textField(content.name === undefined ? content.current : content.name);
    input.maxLength = content.limit;
    input.placeholder = MB.t("workspaces.name");
    input.setAttribute("aria-label", MB.t("workspaces.name"));
    input.dataset.keep = "name";
    var save = button("btn primary", "", MB.single(send));
    function send() {
      if (!save.disabled) act("save", input.value);
    }
    // The name of one that exists takes the tabs of this window in place of its own.
    function label() {
      save.textContent = MB.t(known(input.value) ? "workspaces.update" : "workspaces.save");
      save.disabled = !content.canSave || !input.value.trim();
    }
    input.addEventListener("input", label);
    onEnter(input, function (e) { if (!e.repeat) send(); });
    label();
    var form = el("div", "workspace-form");
    form.append(input, save);

    var error = el("p", "field-error", content.failed ? MB.t("workspaces.failed") : "");
    error.setAttribute("role", "alert");
    var body = el("div", "body");
    body.append(form, error, el("p", "note", MB.t("workspaces.about")));
    panel.append(head(icon("tabs"), MB.t("workspaces.title")), body);

    if (items.length) {
      var list = el("div", "workspaces");
      items.forEach(function (w) { list.appendChild(workspaceRow(w, w.name === content.current, act)); });
      panel.appendChild(list);
    }
    refs = {
      input: input,
      selectAll: true,
      snapshot: function () { return { name: input.value }; },
    };
  }

  function workspaceRow(w, here, act) {
    var row = el("div", "workspace");
    var open = button("row", null, MB.single(function () { act("open", w.name); }));
    open.append(
      el("span", "row-title", w.name),
      el("span", here ? "row-detail is-active" : "row-detail", here ? MB.t("workspaces.here") : MB.plural("workspaces.tabs", w.tabs))
    );
    open.title = w.name;
    row.append(open, removeButton("workspaces.remove", function () { act("remove", w.name); }));
    return row;
  }

  // It can't be undone: a second click on another button.
  function removeButton(label, done) {
    var remove = iconButton("trash", label, MB.single(function () {
      var sure = button("btn ghost", MB.t("workspaces.sure"), MB.single(done));
      sure.addEventListener("blur", function () { sure.replaceWith(remove); });
      remove.replaceWith(sure);
      sure.focus();
    }));
    return remove;
  }

  // ------------------------------------------------------------------
  // Profiles
  // ------------------------------------------------------------------

  function nameField(label, value, limit) {
    var input = textField(value);
    input.maxLength = limit;
    input.placeholder = MB.t(label);
    input.setAttribute("aria-label", MB.t(label));
    return input;
  }

  function renderProfiles(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    function act(what, id, name) { MB.send({ cmd: "profile", act: what, id: id, name: name || "" }); }

    var body = el("div", "body");
    var input = null;
    if (content.full) {
      body.appendChild(el("p", "note", MB.t("profiles.full")));
    } else {
      input = nameField("profiles.name", content.name, content.limit);
      input.dataset.keep = "name";
      var create = button("btn primary", MB.t("profiles.create"), MB.single(send));
      function send() {
        if (!create.disabled) act("new", null, input.value);
      }
      function check() { create.disabled = !input.value.trim(); }
      input.addEventListener("input", check);
      onEnter(input, function (e) { if (!e.repeat) send(); });
      check();
      var form = el("div", "workspace-form");
      form.append(input, create);
      body.appendChild(form);
    }
    var error = el("p", "field-error", content.problem || "");
    error.setAttribute("role", "alert");
    body.append(error, el("p", "note", MB.t("profiles.about")));

    var list = el("div", "workspaces");
    items.forEach(function (p) { list.appendChild(profileRow(p, content.limit, act)); });
    panel.append(head(icon("person"), MB.t("profiles.title")), body, list);
    refs = {
      input: input,
      selectAll: true,
      snapshot: function () { return input ? { name: input.value } : {}; },
    };
  }

  function profileRow(p, limit, act) {
    var row = el("div", "workspace");
    var open = button("row", null, MB.single(function () { if (p.here) close(); else act("open", p.id); }));
    open.append(icon("person"), el("span", "row-title", p.name));
    if (p.here || p.open) {
      open.appendChild(el("span", p.here ? "row-detail is-active" : "row-detail", MB.t(p.here ? "profiles.here" : "profiles.open")));
    }
    open.title = p.name;
    row.append(open, iconButton("edit", "profiles.rename", function () { rename(); }));
    // The main one stays, and the one of this window can't erase itself.
    if (p.id && !p.here) row.appendChild(iconButton("trash", "profiles.remove", function () { ask(); }));

    function back(form) {
      form.replaceWith(row);
      open.focus();
    }
    function onEscape(form) {
      form.addEventListener("keydown", function (e) {
        if (e.key !== "Escape") return;
        e.preventDefault();
        e.stopPropagation();
        back(form);
      });
    }
    function rename() {
      var form = el("div", "workspace-form in-list");
      var name = nameField("profiles.newName", p.name, limit);
      function send() { if (name.value.trim()) act("rename", p.id, name.value); }
      onEnter(name, function (e) { if (!e.repeat) send(); });
      form.append(name, button("btn", MB.t("profiles.save"), MB.single(send)));
      onEscape(form);
      row.replaceWith(form);
      name.focus();
      name.select();
    }
    // It names what is erased, and the button that does it isn't under the pointer.
    function ask() {
      var form = el("div", "profile-question");
      form.setAttribute("role", "alertdialog");
      var title = el("strong", null, MB.t("profiles.removeTitle", { name: p.name }));
      var actions = el("div", "actions");
      var no = button("btn ghost", MB.t("profiles.cancel"), function () { back(form); });
      actions.append(no, button("btn danger", MB.t("profiles.remove"), MB.single(function () { act("remove", p.id); })));
      form.append(title, el("p", "note", MB.t("profiles.removeText")), actions);
      form.setAttribute("aria-label", title.textContent);
      onEscape(form);
      row.replaceWith(form);
      no.focus();
      form.scrollIntoView({ block: "nearest" });
    }
    return row;
  }

  // ------------------------------------------------------------------
  // Installed sites
  // ------------------------------------------------------------------

  function renderWebApps(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    function act(what, site, name) { MB.send({ cmd: "webApp", act: what, site: site, name: name || "" }); }

    var body = el("div", "body");
    var input = null;
    if (content.site) {
      input = textField(content.name === undefined ? content.title : content.name);
      input.maxLength = content.limit;
      input.placeholder = MB.t("webApps.name");
      input.setAttribute("aria-label", MB.t("webApps.name"));
      input.dataset.keep = "name";
      var install = button("btn primary", MB.t("webApps.install"), MB.single(send));
      function send() {
        if (!install.disabled) act("install", content.site, input.value);
      }
      function check() { install.disabled = !input.value.trim(); }
      input.addEventListener("input", check);
      onEnter(input, function (e) { if (!e.repeat) send(); });
      check();
      var form = el("div", "workspace-form");
      form.append(input, install);
      var error = el("p", "field-error", content.failed ? MB.t("webApps.failed") : "");
      error.setAttribute("role", "alert");
      body.append(form, error, el("p", "note", MB.t("webApps.about", { site: content.host })));
    } else {
      body.appendChild(el("p", "note", MB.t("webApps.cannot")));
    }
    panel.append(head(icon("window"), MB.t("webApps.title")), body);

    if (items.length) {
      var list = el("div", "workspaces");
      items.forEach(function (app) {
        var row = el("div", "workspace");
        var open = button("row", null, MB.single(function () { act("open", app.id); }));
        open.append(el("span", "row-title", app.name), el("span", "row-detail", app.host));
        open.title = app.name;
        row.append(open, removeButton("webApps.remove", function () { act("remove", app.id); }));
        list.appendChild(row);
      });
      panel.appendChild(list);
    }
    refs = {
      input: input,
      selectAll: true,
      snapshot: function () { return input ? { name: input.value } : {}; },
    };
  }

  // ------------------------------------------------------------------
  // Extensions: the list, and what is asked before one is added or does more
  // ------------------------------------------------------------------

  function renderExtensions(content) {
    function act(what, id, mark) { MB.send({ cmd: "extension", act: what, id: id || "", mark: mark || "" }); }
    var t = function (key, vars) { return MB.t("extensions." + key, vars); };
    var body = el("div", "body");
    refs = { shape: MB.extensionsShape(content), pins: new Map() };

    // The engine reads this once, when it starts.
    function askRestart() {
      body.appendChild(el("p", "note", t("waits")));
      if (content.privateWindows) body.appendChild(el("p", "note warn", t("waitsPrivate")));
      if (content.downloads) body.appendChild(el("p", "note warn", t("waitsDownloads")));
      var actions = el("div", "actions");
      actions.append(
        button("btn ghost", t("later"), close),
        button("btn primary", t("restart"), MB.single(function () { act("restart"); }))
      );
      body.appendChild(actions);
    }

    if (content.getting) {
      body.appendChild(el("p", "note", t("getting")));
      body.setAttribute("role", "status");
    } else if (content.review) {
      var r = content.review, isOwn = r.source === "own", can = r.may.length > 0;
      ask({
        glyph: extensionIcon(r.icon),
        title: t(r.isUpdate ? "reviewUpdate" : "reviewAdd", { name: r.name }),
        // What doesn't work here comes before the list: that one says what it asks for, and an
        // extension that installs and opens would be taken for one that works.
        content: [isOwn && el("p", "note warn", t("own"))]
          .concat(r.lacks.map(function (what) { return el("p", "note warn", t("warns." + what)); }))
          .concat(can ? t(r.isUpdate ? "canMore" : "can", { version: r.version }) : t("canNothing"), can && rightsList(r.may)),
        answers: [
          { label: t(r.isUpdate ? "keep" : "cancel"), kind: isOwn || can ? "primary" : "", run: function () { act("decline", r.id, r.mark); } },
          { label: t(r.isUpdate ? "allow" : r.lacks.length ? "acceptAnyway" : "accept"), kind: isOwn || can ? "" : "primary", run: function () { act("accept", r.id, r.mark); } },
        ],
      });
      return;
    } else if (content.failure) {
      var failed = el("p", "note warn", t("failed." + content.failure));
      failed.setAttribute("role", "alert");
      body.appendChild(failed);
    } else if (content.sideOffer) {
      var wanted = content.sideOffer, on = el("div", "actions");
      body.appendChild(el("p", "note", t("sideOffer", { name: wanted.name })));
      on.append(
        button("btn ghost", t("later"), close),
        button("btn primary", t("sideTurnOn"), MB.single(function () { act("side", wanted.id, "on"); }))
      );
      body.appendChild(on);
    } else if (content.added) {
      body.appendChild(el("p", "headline", t("added", { name: content.added })));
      if (content.waits) askRestart();
      else body.appendChild(el("p", "note", t("where")));
    } else {
      if (content.canAdd) body.appendChild(button("btn primary", MB.t("chrome.addExtension"), MB.single(function () { act("get"); })));
      if (content.waits) askRestart();
    }
    panel.appendChild(head(icon("puzzle"), t("title")));
    if (body.children.length) panel.appendChild(body);
    if (content.getting) return;

    if (content.items.length && !content.added && !content.sideOffer) {
      var list = el("div", "workspaces");
      content.items.forEach(function (e) { list.appendChild(extensionRow(e, content.runs, act)); });
      panel.appendChild(list);
    }
    panel.appendChild(foot(t("manage"), function () { openPage("settings", "extensions"); }));
  }

  function extensionIcon(data) {
    var wrap = el("span", "site-icon", null);
    if (!data) {
      wrap.appendChild(icon("puzzle"));
      return wrap;
    }
    var img = new Image();
    img.alt = "";
    img.src = data;
    wrap.appendChild(img);
    return wrap;
  }

  // What it may do, a sentence each, with the names that belong to it.
  function rightsList(lines) {
    var list = el("ul", "rights");
    lines.forEach(function (line) {
      var item = el("li", "", MB.t("extensions.may." + line.text));
      if (line.names.length) {
        var names = line.names.join(", ") + (line.more ? " " + MB.plural("extensions.namesMore", line.more) : "");
        item.appendChild(el("span", "names", names));
      }
      list.appendChild(item);
    });
    return list;
  }

  // Only pins changed: the list keeps its place, its focus and its scrolling.
  function patchExtensions(content) {
    if (!refs.pins || refs.shape !== MB.extensionsShape(content)) return false;
    content.items.forEach(function (e) { if (refs.pins.has(e.id)) refs.pins.get(e.id)(e.pinned); });
    return true;
  }

  function extensionRow(e, runs, act) {
    var row = el("div", "workspace");
    var state = e.asks ? "asks" : !e.enabled ? "off" : e.failed ? "refused" : "";
    var use = button("row", null, MB.single(function () {
      act(e.asks ? "review" : "use", e.id);
    }));
    use.disabled = !e.asks && (!e.enabled || !runs);
    use.title = e.name;
    use.append(extensionIcon(e.icon), el("span", "row-title", e.name));
    if (state) use.appendChild(el("span", e.asks ? "row-detail is-active" : "row-detail", MB.t("extensions." + state)));
    row.appendChild(use);
    if (e.enabled) {
      var pin = button("icon-btn");
      pin.appendChild(icon("pin"));
      refs.pins.set(e.id, MB.pinButton(pin, e.name, e.pinned, function (on) { act("pin", e.id, on ? "on" : "off"); }));
      row.appendChild(pin);
    }
    return row;
  }

  // Drop the panel's DOM, timer, state and inline styles.
  function reset() {
    clearTimeout(timer);
    timer = 0;
    refs = null;
    lastHeight = 0;
    panel.textContent = "";
    ["class", "style", "role", "aria-labelledby", "aria-describedby", "data-panel", "data-state"].forEach(function (a) { panel.removeAttribute(a); });
    root.classList.remove("is-clipped");
  }

  function render(content) {
    var kind = PANELS[content.panel];
    if (!kind) return;
    var opening = !current || current.panel !== content.panel;
    var active = document.activeElement;
    var keep = !opening && active && active.dataset.keep;
    if (opening) openedAt = Date.now();
    shownAt = Date.now();

    reset();
    current = content;
    if (content.width > 0) width = content.width;
    panel.style.width = width + "px";
    panel.dataset.panel = content.panel;
    kind.render(content);
    panel.hidden = false;
    if (opening && kind.fade) panel.classList.add("mb-fade-enter");
    if (keep) {
      var same = panel.querySelector('[data-keep="' + keep + '"]');
      if (same) same.focus();
    }
    refocus();
    report();
  }

  panel.addEventListener("animationend", function () {
    panel.classList.remove("mb-fade-enter");
  });

  function focusInput() {
    refs.input.focus();
    if (refs.selectAll) refs.input.select();
  }

  // The view gets the keyboard only once it is on screen: put the caret back
  // in the panel's field when that happens.
  function refocus() {
    if (!current || !refs || !refs.input || document.hidden) return;
    var active = document.activeElement;
    if (active && active.tagName === "INPUT" && panel.contains(active)) return;
    focusInput();
  }
  window.addEventListener("focus", refocus);
  document.addEventListener("visibilitychange", function () {
    shownAt = Date.now();
    refocus();
  });

  // Popovers close when they lose focus (a click anywhere else).
  var CLOSE_ON_BLUR = ["bookmark", "shield", "downloads", "tabSearch", "contextMenu", "passwordAutofill", "timeMachine", "workspaces", "profiles", "webApps", "extensions"];

  window.addEventListener("blur", function () {
    if (!current || CLOSE_ON_BLUR.indexOf(current.panel) < 0) return;
    // Ignore transient WebView2 focus-handoff blur events right after opening.
    if (Date.now() - openedAt < 300) return;
    if (refs && refs.acted) return; // Rust closes the menu after running the action
    if (current.panel === "bookmark" && refs) MB.send({ cmd: "saveBookmark", url: current.url, title: refs.input.value });
    MB.send({ cmd: "closeOverlay", focus: false }); // Rust answers with ov.hide()
  });

  // Arrow keys and Enter for the panels that own them. True = handled.
  function panelKey(e) {
    var rows = refs.rows;
    var step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (current.panel === "contextMenu") return menuKey(e);
    if (e.ctrlKey || e.metaKey || e.altKey) return false;
    if (current.panel === "tabSearch" && rows.length) {
      if (step) {
        selectTab((refs.selected + step + rows.length) % rows.length, true);
        return true;
      }
      if (e.key === "Enter") {
        rows[Math.max(refs.selected, 0)].activate();
        close();
        return true;
      }
      // After the last letter there is nothing to erase: the key closes the selected tab.
      var remove = rows[Math.max(refs.selected, 0)].remove;
      if (e.key === "Delete" && !e.shiftKey && !e.repeat && remove && refs.input.selectionStart === refs.input.value.length) {
        remove();
        return true;
      }
    }
    if (current.panel === "passwordAutofill" && step && rows.length) {
      var at = rows.indexOf(document.activeElement);
      rows[at < 0 ? (step > 0 ? 0 : rows.length - 1) : (at + step + rows.length) % rows.length].focus();
      return true;
    }
    if (current.panel === "downloads" && e.key === "Escape" && refs.strips.some(function (s) { return !s.node.hidden; })) {
      toggleStrip(null);
      return true;
    }
    return false;
  }

  window.addEventListener("keydown", function (e) {
    if (current && refs && panelKey(e)) {
      e.preventDefault();
      return;
    }
    if (refs && refs.isQuestion) MB.keepTabIn(panel, e);
    if (e.key !== "Escape" || e.ctrlKey || e.metaKey || e.altKey) return;
    e.preventDefault();
    if (current && refs && current.panel === "find") MB.send({ cmd: "findClose" });
    else if (refs && refs.no) refs.no();
    else close();
  }, true);

  document.addEventListener("contextmenu", function (e) {
    if (e.target.tagName !== "INPUT" || e.target.type === "checkbox") e.preventDefault();
  });

  // New data for the panel on screen, in place when the panel can.
  function patch(content) {
    var kind = PANELS[content.panel];
    if (!refs || !kind || !kind.patch || (content.width > 0 && content.width !== width)) return false;
    if (kind.patch(content) === false) return false;
    current = content;
    return true;
  }

  window.ov = {
    showOptions: showOptions,
    show: function (content) {
      if (!content || typeof content !== "object") return;
      if (content.appearance) MB.applyAppearance(content.appearance);
      var again = current && current.panel === content.panel;
      if (again && (content.panel === "suggestions" || content.panel === "tabSearch") && patch(content)) {
        lastHeight = 0; // the anchor may have moved: Rust places the view on the next report
        report();
        return;
      }
      render(content);
    },
    // Fresh data for the panel on screen (keeps focus and typed text).
    update: function (content) {
      if (!content || !current || content.panel !== current.panel) return;
      if (content.appearance) MB.applyAppearance(content.appearance);
      if (content.panel === "bookmark") return; // never overwrite typing
      if (!patch(content)) render(content);
    },
    hide: function () {
      current = null;
      openedAt = 0;
      panel.hidden = true;
      reset();
    },
    setLocale: function (strings, meta) {
      MB.setLocale(strings, meta);
      if (!current || !refs) return;
      render(Object.assign({}, current, refs.snapshot ? refs.snapshot() : null));
    },
    select: function (index) {
      if (current && refs && current.panel === "suggestions") selectRow(refs.rows, Number(index));
    },
    addressRefused: function (text) {
      if (current && refs && current.panel === "bookmark") refs.refuse(String(text));
    },
    menuZoom: function (percent) { menuZoom(String(percent)); },
    findResult: function (r) {
      if (r && current && refs && current.panel === "find") setFindCount(Number(r.total) || 0, Number(r.current) || 0);
    },
  };

  MB.send({ cmd: "overlayReady" });
})();
