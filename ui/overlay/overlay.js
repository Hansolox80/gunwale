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
      actions.appendChild(iconButton("close", "overlay.downloadsRemove", MB.single(command("removeDownload"))));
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
  var ACTION_ICONS = {
    newTabRight: "plus",
    newTab: "plus",
    groupNewTab: "plus",
    addToNewGroup: "folder",
    openInSplit: "split",
    openLinkSplit: "split",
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
    var slot = el("span", "menu-icon");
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
    return item.label || "";
  }

  // Fill `container` with rows for `items`; returns the entries for the keyboard.
  function buildMenu(container, items, parent) {
    var entries = [];
    items.forEach(function (item) {
      if (!item || item.type === "separator") {
        var sep = el("div", "menu-sep");
        sep.setAttribute("role", "separator");
        container.appendChild(sep);
        return;
      }
      var row = button("row menu-item" + (item.danger ? " is-danger" : ""));
      row.tabIndex = -1;
      row.setAttribute("role", typeof item.checked === "boolean" ? "menuitemcheckbox" : "menuitem");
      if (typeof item.checked === "boolean") row.setAttribute("aria-checked", String(item.checked));
      if (item.disabled) row.setAttribute("aria-disabled", "true");
      row.append(menuIcon(item), el("span", "menu-label", menuLabel(item)));
      if (item.submenu) {
        row.setAttribute("aria-haspopup", "menu");
        row.setAttribute("aria-expanded", "false");
        row.appendChild(icon("chevron"));
      } else if (item.shortcut) {
        row.appendChild(el("span", "menu-shortcut", item.shortcut));
      }
      container.appendChild(row);
      row.entry = { item: item, row: row, parent: parent };
      entries.push(row.entry);
    });
    return entries;
  }

  function renderContextMenu(content) {
    panel.setAttribute("role", "menu");
    refs = { entries: [], focus: null, sub: null, acted: false };
    refs.entries = buildMenu(panel, Array.isArray(content.items) ? content.items : [], null);
  }

  // Every row on screen, top to bottom, open submenu included.
  function menuEntries() {
    var list = refs.entries.slice();
    if (refs.sub) {
      list.splice.apply(list, [list.indexOf(refs.sub.parent) + 1, 0].concat(refs.sub.entries));
    }
    return list;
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

  // `step`: 1 or -1 from the focused row; "first" / "last" jump to an end.
  function moveMenu(step) {
    var list = menuEntries().filter(function (e) { return !e.item.disabled; });
    if (!list.length) return;
    var at = list.indexOf(refs.focus);
    var next = step === "first" ? 0
      : step === "last" ? list.length - 1
      : at < 0 ? (step > 0 ? 0 : list.length - 1)
      : (at + step + list.length) % list.length;
    focusEntry(list[next], true);
  }

  function closeSubmenu() {
    var sub = refs.sub;
    if (!sub) return;
    if (refs.focus && refs.focus.parent) focusEntry(sub.parent);
    refs.sub = null;
    sub.node.remove();
    sub.parent.row.setAttribute("aria-expanded", "false");
  }

  // Submenus unfold in place, under their row.
  function openSubmenu(entry, byHover) {
    if (!refs.sub || refs.sub.parent !== entry) {
      closeSubmenu();
      var node = el("div", "submenu");
      node.setAttribute("role", "menu");
      node.setAttribute("aria-label", entry.item.label || "");
      refs.sub = { node: node, parent: entry, entries: buildMenu(node, entry.item.submenu, entry) };
      entry.row.after(node);
      entry.row.setAttribute("aria-expanded", "true");
    }
    refs.sub.byHover = byHover;
  }

  function enterSubmenu(entry) {
    openSubmenu(entry, false);
    var first = refs.sub.entries.find(function (e) { return !e.item.disabled; });
    if (first) focusEntry(first, true);
  }

  function runEntry(entry) {
    var item = entry.item;
    if (item.disabled || !item.action) return;
    refs.acted = true;
    MB.send({
      cmd: "contextMenuAction",
      action: item.action,
      tabId: item.tabId != null ? item.tabId : null,
      groupId: item.groupId != null ? item.groupId : null,
      value: item.value != null ? item.value : null,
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
    if (!entry.item.submenu) runEntry(entry);
    else if (refs.sub && refs.sub.parent === entry && !refs.sub.byHover) closeSubmenu();
    else openSubmenu(entry, false);
  });

  // Returns true when the key belonged to the menu.
  function menuKey(e) {
    if (e.ctrlKey || e.metaKey || e.altKey) return false;
    var entry = refs.focus;
    switch (e.key) {
      case "ArrowDown": moveMenu(1); break;
      case "ArrowUp": moveMenu(-1); break;
      case "Tab": moveMenu(e.shiftKey ? -1 : 1); break;
      case "Home": moveMenu("first"); break;
      case "End": moveMenu("last"); break;
      case "ArrowRight":
        if (entry && entry.item.submenu) enterSubmenu(entry);
        break;
      case "ArrowLeft":
        closeSubmenu();
        break;
      case "Enter":
      case " ":
        if (entry && entry.item.submenu) enterSubmenu(entry);
        else if (entry) runEntry(entry);
        break;
      case "Escape":
        if (refs.sub) closeSubmenu();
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
    function notNow() { act("notNow"); }
    function save() { act("save", { username: user.value, password: pass.value }); }

    var user = textField(content.username);
    var userLabel = el("label", "field-label", MB.t("loginPopup.usernameLabel"));
    userLabel.appendChild(user);

    var pass = textField(content.password);
    pass.type = "password";
    var eye = button("icon-btn", null, function () {
      pass.type = pass.type === "password" ? "text" : "password";
      syncEye();
    });
    function syncEye() {
      var shown = pass.type === "text";
      eye.replaceChildren(icon(shown ? "eyeOff" : "eye"));
      setLabel(eye, MB.t(shown ? "loginPopup.hidePassword" : "loginPopup.showPassword"));
    }
    syncEye();
    var passWrap = el("span", "field-wrap");
    passWrap.append(pass, eye);
    var passLabel = el("label", "field-label", MB.t("loginPopup.passwordLabel"));
    passLabel.appendChild(passWrap);

    onEnter(user, save);
    onEnter(pass, save);

    var actions = el("div", "actions");
    actions.append(
      button("btn ghost push", MB.t("loginPopup.neverSite"), function () { act("never"); }),
      button("btn", MB.t("loginPopup.notNow"), notNow),
      button("btn primary", MB.t(isUpdate ? "loginPopup.update" : "loginPopup.save"), save)
    );

    var body = el("div", "body");
    body.append(userLabel, passLabel, actions);
    var title = MB.t(isUpdate ? "loginPopup.updateTitle" : "loginPopup.saveTitle", { host: content.host || "" });
    panel.append(head(icon("key"), title, [iconButton("close", "overlay.close", notNow)]), body);
    refs = {
      input: user.value ? null : user,
      snapshot: function () { return { username: user.value, password: pass.value }; },
    };
  }

  // The window has several tabs, and the person wants to be asked before it closes.
  function renderCloseQuestion(content) {
    var stop = el("input", "switch");
    stop.type = "checkbox";
    var actions = el("div", "actions");
    var yes = button("btn primary", MB.t("overlay.closeWindow"), function () {
      MB.send({ cmd: "closeWindowNow", askAgain: !stop.checked });
    });
    actions.append(button("btn", MB.t("overlay.cancel"), close), yes);
    var body = el("div", "body");
    if (content.comeBack) body.appendChild(el("p", "note", MB.t("overlay.closeTabsBack")));
    if (content.canStopAsking) {
      var row = el("label", "switch-row", MB.t("overlay.dontAskAgain"));
      row.appendChild(stop);
      body.appendChild(row);
    }
    body.appendChild(actions);
    panel.setAttribute("role", "alertdialog");
    panel.append(head(icon("tabs"), MB.plural("overlay.closeTabs", Number(content.tabs) || 0), []), body);
    refs = { input: yes, snapshot: function () { return {}; } };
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
    timeMachine: { render: renderTimeMachine, fade: true },
    workspaces: { render: renderWorkspaces, fade: true },
    webApps: { render: renderWebApps, patch: patchWebApps, fade: true },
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

    if (content.brief) {
      var line = el("div", "machine-line");
      line.dataset.state = state;
      line.append(icon(state === "saved" || state === "same" ? "check" : state === "saving" ? "rewind" : "warning"),
        el("span", "", MB.t("machine." + (state || "saving"))));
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
    if (content.host) {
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
    } else if (!content.host) {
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
  // Installed sites
  // ------------------------------------------------------------------

  // The picture of a site or an installed app: its own square picture, else the icon of the page
  // (when there is one), else the letter.
  function siteLogo(logo, favicon, name, site, className) {
    var wrap = el("span", className);
    function fallback() {
      return favicon ? siteIcon(favicon, monogram(name, site)) : monogram(name, site);
    }
    if (logo && /^data:image\/png;base64,[A-Za-z0-9+/]+=*$/.test(logo)) {
      var img = new Image();
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("error", function () { wrap.replaceChildren(fallback()); }, { once: true });
      img.src = logo;
      wrap.appendChild(img);
    } else {
      wrap.appendChild(fallback());
    }
    return wrap;
  }

  function infoLine(glyph, value, cls) {
    var line = el("div", cls || "web-app-line");
    line.appendChild(icon(glyph));
    if (typeof value === "string") line.appendChild(el("span", "", value));
    else line.appendChild(value);
    return line;
  }

  function webAppTheme(theme) {
    var row = el("span", "web-app-theme");
    var swatch = el("span", "web-app-swatch");
    var label = /^#[0-9a-f]{6}$/i.test(String(theme || "")) ? theme.toLowerCase() : "";
    if (label) {
      swatch.style.background = label;
      swatch.title = MB.t("webApps.themeColor");
    } else {
      swatch.classList.add("is-auto");
    }
    row.append(swatch, el("span", "web-app-value", label || MB.t("webApps.themeAuto")));
    return row;
  }

  function webAppPreview(content) {
    var shown = content.name || content.title || content.host || "";
    var preview = el("div", "web-app-preview");
    var info = el("div", "web-app-info");
    var address = displayUrl(content.site);
    var site = infoLine("link", address, "web-app-line");
    site.title = address;
    site.setAttribute("aria-label", MB.t("webApps.website") + ": " + address);
    info.append(
      el("div", "web-app-heading", shown),
      site,
      infoLine("palette", webAppTheme(content.theme), "web-app-line")
    );
    preview.append(siteLogo(content.icon, content.favicon, shown, content.site, "web-app-logo"), info);
    return preview;
  }

  function webAppFacts() {
    var box = el("div", "web-app-facts");
    box.append(
      el("div", "section-title", MB.t("webApps.facts")),
      infoLine("window", MB.t("webApps.window"), "web-app-fact"),
      infoLine("pin", MB.t("webApps.pinTitle"), "web-app-fact"),
      el("p", "note", MB.t("webApps.pinHint"))
    );
    return box;
  }

  // While the person writes the name, the preview says it too.
  function setWebAppHeading(preview, text) {
    var heading = preview && preview.querySelector(".web-app-heading");
    if (heading) heading.textContent = text;
  }

  function renderWebApps(content) {
    var items = Array.isArray(content.items) ? content.items : [];
    function act(what, site, name) { MB.send({ cmd: "webApp", act: what, site: site, name: name || "" }); }

    var body = el("div", "body");
    var input = null;
    var check = null;
    var error = null;
    var preview = null;
    if (content.site) {
      preview = webAppPreview(content);
      // The name that the site's manifest gave, or the title of the page, until the person writes another.
      input = textField(content.name == null ? content.title : content.name);
      input.id = "webapp-name";
      input.maxLength = content.limit;
      input.placeholder = MB.t("webApps.name");
      input.setAttribute("aria-label", MB.t("webApps.name"));
      input.dataset.keep = "name";
      var install = button("btn primary", MB.t("webApps.install"), MB.single(send));
      function send() {
        if (!install.disabled) act("install", content.site, input.value);
      }
      check = function () { install.disabled = !input.value.trim(); };
      input.addEventListener("input", check);
      input.addEventListener("input", function () {
        if (refs) refs.edited = true;
        if (refs) setWebAppHeading(refs.preview, input.value.trim() || content.host || "");
      });
      onEnter(input, function (e) { if (!e.repeat) send(); });
      check();
      var label = el("label", "field-label", MB.t("webApps.name"));
      label.htmlFor = "webapp-name";
      var form = el("div", "workspace-form");
      form.append(input, install);
      var field = el("div", "web-app-field");
      field.append(label, form);
      error = el("p", "field-error", content.failed ? MB.t("webApps.failed") : "");
      error.setAttribute("role", "alert");
      body.append(preview, field, error, el("p", "note", MB.t("webApps.about", { site: content.host })), webAppFacts());
    } else {
      body.appendChild(el("p", "note", MB.t("webApps.cannot")));
    }
    panel.append(head(icon("window"), MB.t("webApps.title")), body);

    if (items.length) {
      var installed = el("div", "web-app-installed");
      installed.appendChild(el("div", "section-title", MB.t("webApps.installed")));
      var list = el("div", "workspaces");
      items.forEach(function (app) {
        var row = el("div", "workspace");
        var open = button("row", null, MB.single(function () { act("open", app.id); }));
        open.append(
          siteLogo(app.icon, null, app.name, app.host, "row-logo"),
          el("span", "row-title", app.name),
          el("span", "row-detail", app.host)
        );
        open.title = app.name;
        row.append(open, removeButton("webApps.remove", function () { act("remove", app.id); }));
        list.appendChild(row);
      });
      installed.appendChild(list);
      panel.appendChild(installed);
    }
    refs = {
      input: input,
      selectAll: true,
      edited: !!content.edited,
      check: check,
      error: error,
      preview: preview,
      snapshot: function () { return input ? { name: input.value, edited: !!refs.edited } : {}; },
    };
  }

  // The manifest arrived after the panel opened: its name fills the field only while nothing was typed,
  // and its picture and colour replace what the page's icon and the settings showed.
  // A failed try only says so in the line below the field, so the typed name stays.
  function patchWebApps(content) {
    if (!refs || !current || current.site !== content.site) return false;
    var name = content.name == null ? content.title : content.name;
    if (refs.preview && refs.preview.parentNode && content.site) {
      var next = webAppPreview(content);
      refs.preview.replaceWith(next);
      refs.preview = next;
      if (refs.input && refs.edited) setWebAppHeading(next, refs.input.value.trim() || content.host || "");
    }
    if (refs.input && !refs.edited && name && refs.input.value !== name) {
      refs.input.value = name;
      if (refs.check) refs.check();
    }
    if (refs.error) refs.error.textContent = content.failed ? MB.t("webApps.failed") : "";
    return true;
  }

  // Drop the panel's DOM, timer, state and inline styles.
  function reset() {
    clearTimeout(timer);
    timer = 0;
    refs = null;
    lastHeight = 0;
    panel.textContent = "";
    ["class", "style", "role", "data-panel", "data-state"].forEach(function (a) { panel.removeAttribute(a); });
    root.classList.remove("is-clipped");
  }

  function render(content) {
    var kind = PANELS[content.panel];
    if (!kind) return;
    var opening = !current || current.panel !== content.panel;
    var active = document.activeElement;
    var keep = !opening && active && active.dataset.keep;
    if (opening) openedAt = Date.now();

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
  document.addEventListener("visibilitychange", refocus);

  // Popovers close when they lose focus (a click anywhere else).
  var CLOSE_ON_BLUR = ["bookmark", "shield", "downloads", "tabSearch", "contextMenu", "passwordAutofill", "timeMachine", "workspaces", "webApps"];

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
    if (e.key !== "Escape" || e.ctrlKey || e.metaKey || e.altKey) return;
    e.preventDefault();
    if (current && refs && current.panel === "find") MB.send({ cmd: "findClose" });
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
    show: function (content) {
      if (!content || typeof content !== "object") return;
      if (content.appearance) MB.applyAppearance(content.appearance);
      var again = current && current.panel === content.panel;
      if (again && (content.panel === "suggestions" || content.panel === "tabSearch") && patch(content)) {
        lastHeight = 0; // the anchor may have moved: Rust places the view on the next report
        report();
        return;
      }
      // The panel of installed sites comes again when a try fails or an app goes: the name the
      // person typed stays in the field for the same site. Another page starts with its own name.
      if (again && content.panel === "webApps" && refs && refs.snapshot && current && current.site === content.site) {
        content = Object.assign({}, content, refs.snapshot());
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
    findResult: function (r) {
      if (r && current && refs && current.panel === "find") setFindCount(Number(r.total) || 0, Number(r.current) || 0);
    },
  };

  MB.send({ cmd: "overlayReady" });
})();
