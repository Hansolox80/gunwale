// Reads the page that is open and changes nothing in it. It runs once for a snapshot, in a script world
// of its own that the page can't see (`platform::read_page`), and answers with one JSON text. What must
// never be saved (what was typed, scripts, frames) is left out here and again in `page.rs`.
//
// `body` is a flat list: a text, [name, attributes] where an element starts, 0 where it ends. Three
// names are ours: "#shadow" (a shadow root), "#css" (a style sheet, by its number) and "#hole" (a frame,
// a video or a drawing: only its place is kept).
//
// `live`: the person wants to keep the scripts too. They are only named here, never read.
(function (live) {
  "use strict";
  var MOST_NODES = 40000;
  var MOST_TEXT = 2000000;
  var MOST_CSS = 3000000;
  var MOST_REST = 8000000; // letters of attributes and of pictures that are in the page itself
  var MOST_IMAGES = 300;
  var MOST_SCRIPTS = 200;
  var MOST_RENDERED = 4000000;
  var LONGEST_LOOK = 30; // ms, for the pictures that style sheets show

  var OUT = { script: 1, noscript: 1, template: 1, link: 1, meta: 1, base: 1, title: 1, style: 1, source: 1, track: 1, param: 1 };
  var HOLES = { iframe: 1, frame: 1, object: 1, embed: 1, canvas: 1, audio: 1, video: 1, portal: 1, fencedframe: 1 };
  var KEPT = {};
  ("class id style alt title width height colspan rowspan align valign bgcolor color face size dir lang role open type " +
    "placeholder start reversed cellpadding cellspacing border nowrap span hidden aria-label typeof rel").split(" ").forEach(function (n) { KEPT[n] = 1; });

  var body = [];
  var nodes = 0;
  var chars = 0;
  var css = 0;
  var rest = 0;
  var cut = false;
  var form = "";
  var sheets = [];
  var sheetNumbers = new Map();
  var images = [];
  var imageNumbers = new Map();
  var named = {};

  // A sheet that is a file is only named: the engine still has the file. The others are texts.
  function rulesOf(sheet, into) {
    var owner = sheet.ownerNode;
    var text = owner && owner.localName === "style" ? owner.textContent : "";
    var rules = null;
    try { rules = sheet.cssRules; } catch (e) { /* of another site */ }
    for (var i = 0; rules && i < rules.length && (rules[i].type === 3 || rules[i].type === 0 || rules[i].type === 4); i++) {
      if (rules[i].type === 3 && rules[i].styleSheet) rulesOf(rules[i].styleSheet, into);
    }
    if (sheet.href) { into.push({ u: sheet.href }); return; }
    if (!text.trim()) {
      text = "";
      for (i = 0; rules && i < rules.length && css + text.length < MOST_CSS; i++) text += rules[i].cssText + "\n";
    }
    if (css + text.length > MOST_CSS) { cut = true; return; }
    css += text.length;
    if (text) into.push({ c: text });
  }

  // The numbers of what a sheet became. Shadow roots share them.
  function sheet(one) {
    if (one.disabled) return [];
    var known = sheetNumbers.get(one);
    if (known) return known;
    var into = [];
    var media = "";
    rulesOf(one, into);
    try { media = one.media.mediaText; } catch (e) { /* none */ }
    known = into.map(function (part) {
      if (media) part.m = media;
      sheets.push(part);
      (part.c || "").replace(/\[\s*([\w-]+)/g, function (_, name) { named[name.toLowerCase()] = 1; });
      return sheets.length - 1;
    });
    sheetNumbers.set(one, known);
    return known;
  }

  function sheetsOf(root) {
    var all = [];
    [root.styleSheets, root.adoptedStyleSheets].forEach(function (list) {
      for (var i = 0; list && i < list.length; i++) all = all.concat(sheet(list[i]));
    });
    return all;
  }

  function image(url, el, width, height, alt) {
    var at = imageNumbers.get(url);
    if (at !== undefined) return at;
    if (!url || images.length >= MOST_IMAGES || !/^(https?:|data:image\/)/i.test(url) || url.length > 200000) return -1;
    if ((rest += url.length) > MOST_REST) { cut = true; return -1; }
    var box = el.getBoundingClientRect();
    images.push({ u: url, w: width, h: height, a: String(alt || "").slice(0, 300), x: Math.round(box.width), y: Math.round(box.height), t: Math.round(box.top + scrollY) });
    imageNumbers.set(url, images.length - 1);
    return images.length - 1;
  }

  function attributes(el, name, svg) {
    var out = {};
    for (var i = 0; i < el.attributes.length; i++) {
      var key = el.attributes[i].name;
      var value = el.attributes[i].value;
      if (value.length > (key === "style" || key === "d" || key === "points" ? 20000 : 1500)) continue;
      if (svg ? /href$/i.test(key) && value[0] !== "#" : !KEPT[key] && !named[key] && !/^(data|aria)-[\w-]*$/.test(key)) continue;
      // The rules of a sheet that is a file aren't read here. They can name such an attribute.
      if (!svg && /^(data|aria)-/.test(key) && !KEPT[key] && !named[key] && value.length > 60) continue;
      if ((rest += key.length + value.length) > MOST_REST) { cut = true; break; }
      out[key] = value;
    }
    if (name === "a" || name === "area") {
      delete out.href;
      if (typeof el.href === "string" && /^https?:/i.test(el.href) && el.href.length < 4000) out.href = el.href;
    }
    return out;
  }

  // An element without a box of its own (`display: contents`) still shows what is in it.
  function gone(el) {
    return Boolean(el.checkVisibility) && !el.checkVisibility() && getComputedStyle(el).display !== "contents";
  }

  function read(n, svg, pre) {
    if (n.nodeType === 3) {
      var text = pre ? n.data : n.data.replace(/\s+/g, " ");
      if (chars + text.length > MOST_TEXT) cut = true;
      else if (text) { chars += text.length; body.push(text); }
      return;
    }
    if (n.nodeType !== 1) return;
    var name = n.localName;
    if (OUT[name] || !/^[a-z][\w.-]*$/i.test(name)) return;
    if (++nodes > MOST_NODES) { cut = true; return; }
    var inSvg = svg || name === "svg";
    if (HOLES[name]) {
      if (gone(n)) return;
      var hole = n.getBoundingClientRect();
      body.push(["#hole", { w: Math.round(hole.width), h: Math.round(hole.height), i: name === "video" ? image(n.poster, n, 0, 0, "") : -1, class: n.getAttribute("class") || "" }], 0);
      return;
    }
    var at = attributes(n, name, inSvg);
    if (!inSvg && name !== "br" && name !== "wbr" && name !== "col" && name !== "colgroup" && gone(n)) {
      if (name !== "input") body.push([name, at], 0);
      return;
    }
    if (name === "input") {
      var type = (n.type || "text").toLowerCase();
      // Also in a shadow root, where `querySelectorAll` doesn't look.
      if (type === "password") form = "password";
      else if (!form && /^cc-/i.test(n.getAttribute("autocomplete") || "")) form = "card";
      if (/^(submit|button|reset)$/.test(type)) at.value = String(n.value).slice(0, 200);
      if (type !== "hidden") body.push([name, at], 0);
      return;
    }
    if (name === "img") at["#i"] = image(n.currentSrc || n.src, n, n.naturalWidth, n.naturalHeight, n.alt);
    body.push([name, at]);
    // What the person typed or chose stays out of it.
    if (name !== "img" && name !== "textarea" && name !== "select" && !(n.isContentEditable && !(n.parentNode && n.parentNode.isContentEditable))) {
      if (n.shadowRoot) {
        body.push(["#shadow", {}]);
        sheetsOf(n.shadowRoot).forEach(function (i) { if (++nodes <= MOST_NODES) body.push(["#css", { i: i }], 0); });
        inside(n.shadowRoot, inSvg, pre);
        body.push(0);
      }
      inside(n, inSvg && name !== "foreignObject" && name !== "desc" && name !== "title", pre || name === "pre");
    }
    body.push(0);
  }

  function inside(parent, svg, pre) {
    for (var c = parent.firstChild; c && !cut; c = c.nextSibling) read(c, svg, pre);
  }

  function visible(selector) {
    return Array.prototype.some.call(document.querySelectorAll(selector), function (el) {
      return !el.checkVisibility || el.checkVisibility();
    });
  }

  function backgrounds() {
    var found = [];
    var end = performance.now() + LONGEST_LOOK;
    function look(all) {
      for (var i = 0; i < all.length && found.length < 60 && (i % 32 || performance.now() < end); i++) {
        take(getComputedStyle(all[i]).backgroundImage);
      }
    }
    function take(shown) {
      if (shown.indexOf("url(") === -1) return;
      shown.replace(/url\(\s*(["'])(https?:.+?)\1\s*\)/g, function (_, quote, url) { if (found.indexOf(url) === -1) found.push(url); });
    }
    // The pictures of the content first: a style sheet can't know them. The rest are mostly icons.
    var own = document.body.querySelectorAll('[style*="url("]');
    look(own);
    // Some are only named in a variable, for a `::before`.
    for (var i = 0; i < own.length && found.length < 60; i++) take(own[i].getAttribute("style"));
    look(document.body.querySelectorAll("*"));
    return found;
  }

  // The address that the page came from: scripts can have changed the one it has now.
  function documentUrl() {
    var loaded = performance.getEntriesByType("navigation")[0];
    return (loaded ? loaded.name : location.href).split("#")[0];
  }

  // The engine forgets the text of a page whose scripts gave it another address, as most apps do. This
  // is the page as it is now, without what the person wrote in it.
  function rendered() {
    var copy = document.documentElement.cloneNode(true);
    // What was loaded after the address changed is named from there, and not from where the page came from.
    var loaded = new Set(performance.getEntriesByType("resource").map(function (r) { return r.name; }));
    copy.querySelectorAll("script[src], img[src], input[src], link[href]").forEach(function (e) {
      var name = e.localName === "link" ? "href" : "src";
      try {
        var now = new URL(e.getAttribute(name), document.baseURI).href;
        if (loaded.has(now)) e.setAttribute(name, now);
      } catch (_) { /* no address */ }
    });
    copy.querySelectorAll('textarea, [contenteditable]:not([contenteditable="false"])').forEach(function (e) { e.textContent = ""; });
    // Some scripts write what is typed into the attribute too.
    copy.querySelectorAll("input:not([type=button i], [type=submit i], [type=reset i], [type=checkbox i], [type=radio i])")
      .forEach(function (e) { e.removeAttribute("value"); });
    var text = (document.compatMode === "BackCompat" ? "" : "<!DOCTYPE html>") + copy.outerHTML;
    return text.length > MOST_RENDERED ? "" : text;
  }

  function scripts() {
    var found = new Set();
    Array.prototype.forEach.call(document.scripts, function (s) { if (s.src) found.add(s.src); });
    // The ones that other scripts loaded, modules too.
    performance.getEntriesByType("resource").forEach(function (r) {
      if (r.initiatorType === "script" || /\.m?js(\?|$)/i.test(r.name)) found.add(r.name);
    });
    return Array.from(found).filter(function (url) { return url.length < 4000; }).slice(0, MOST_SCRIPTS);
  }

  if (!document.body || !/html/.test(document.contentType)) return JSON.stringify({ kind: "none", url: location.href });
  var order = sheetsOf(document);
  var fonts = [];
  if (document.fonts) document.fonts.forEach(function (f) {
    var name = f.family.replace(/^["']|["']$/g, "");
    if (f.status === "loaded" && fonts.indexOf(name) === -1) fonts.push(name);
  });
  form = visible("input[type=password]") ? "password" : visible("input[autocomplete^=cc-]") ? "card" : "";
  if (!form) inside(document.body, false, false);
  if (form) { body = []; images = []; }
  return JSON.stringify({
    kind: "page",
    url: location.href,
    base: document.baseURI,
    title: document.title,
    quirks: document.compatMode === "BackCompat",
    dark: matchMedia("(prefers-color-scheme: dark)").matches,
    width: innerWidth,
    form: form,
    root: attributes(document.documentElement, "html", false),
    frame: attributes(document.body, "body", false),
    body: body,
    order: order,
    sheets: sheets,
    images: images,
    backgrounds: form ? [] : backgrounds(),
    fonts: fonts,
    cut: cut,
    document: live && !form ? documentUrl() : "",
    scripts: live && !form ? scripts() : [],
    rendered: live && !form ? rendered() : "",
  });
})
