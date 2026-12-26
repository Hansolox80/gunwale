// The address of the link under the pointer, in a corner of the page. Runs inside the page
// (src/link_preview.rs): one script for the three systems.
//
// It takes nothing from the page but the address, and leaves one empty element in it, which only
// shows while a link is under the pointer. Nothing listens to the scrolling or to every movement
// of the pointer before that.

// `href` in at most `max` columns. The host is what a link is judged by: it is never shortened
// while it fits. Then comes the end of the path, then the start of the query. Letters with their
// accents, escapes ("%C3%A9") and names like "xn--..." stay whole.
function mbLinkText(href, max) {
  "use strict";
  var UNIT = /%(?:[c-dC-D][0-9a-fA-F]%|[eE][0-9a-fA-F]%[0-9a-fA-F]{2}%|[fF][0-7]%[0-9a-fA-F]{2}%[0-9a-fA-F]{2}%)?[0-9a-fA-F]{2}|\P{M}\p{M}*|\p{M}+/gu;
  var WIDE = /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe6f\uff01-\uff60\uffe0-\uffe6]|\p{Extended_Pictographic}/u;

  // Escaped letters of other alphabets can be read. Spaces, signs with a meaning in an address and
  // what nobody would see stay escaped.
  function units(text) {
    return text.replace(/(?:%[0-9a-fA-F]{2})+/g, function (run) {
      try {
        return decodeURIComponent(run).replace(/[^\p{L}\p{M}\p{N}\p{S}\p{P}]|[\x00-\x7f]/gu, function (c) {
          return encodeURIComponent(c);
        });
      } catch (_) {
        return run; // not UTF-8
      }
    }).match(UNIT) || [];
  }

  function columns(unit) {
    return unit[0] === "%" ? unit.length : WIDE.test(unit) ? 2 : 1;
  }

  function size(list) {
    return list.reduce(function (sum, unit) { return sum + columns(unit); }, 0);
  }

  // As much of the start, or of the end, as `room` takes.
  function fit(list, room, end) {
    var n = 0;
    while (n < list.length && (room -= columns(list[end ? list.length - 1 - n : n])) >= 0) n++;
    return end ? list.slice(list.length - n) : list.slice(0, n);
  }

  function start(list, room) {
    return size(list) <= room ? list.join("") : room > 0 ? fit(list, room - 1).join("") + "…" : "";
  }

  href = href.slice(0, 4096);
  var parts = /^([a-z][a-z0-9+.-]*:\/\/)(?:[^\/?#]*@)?([^\/?#]*)([^?#]*)(.*)$/i.exec(href);
  if (!parts) return start(units(href), max); // mailto:, tel:, javascript:

  var room = max - parts[1].length - parts[2].length;
  if (room < 0) {
    // The end of a long host says whose it is.
    var tail = parts[2].slice(parts[1].length + 1 - max);
    return parts[1] + "…" + tail.slice(Math.max(tail.indexOf("."), 0));
  }
  var origin = parts[1] + parts[2];
  var path = units(parts[3]);
  var rest = units(parts[4]);
  if (!rest.length && parts[3] === "/") return origin;

  var left = room - size(path);
  if (left >= size(rest)) return origin + path.join("") + rest.join("");
  if (left > 0) return origin + path.join("") + start(rest, left);

  // "/a/b/c/report.html?x=1" becomes "/a/…/report.html?x…".
  var at = path.lastIndexOf("/", path.length - 2);
  var name = path.slice(Math.max(at, 0));
  left = room - size(name) - 1;
  if (at > 0 && left > 0) {
    var head = fit(path.slice(0, at), left);
    head = head.slice(0, head.lastIndexOf("/") + 1);
    return origin + head.join("") + "…" + name.join("") + start(rest, left - size(head));
  }
  if (room < 2) return origin;
  // One long name: both of its ends.
  var half = Math.floor((room - 1) / 2);
  return origin + fit(path, room - 1 - half).join("") + "…" + fit(path, half, true).join("");
}

// `look`: the colours of the theme. `ours`: a page of the browser itself, whose own links have no
// address worth showing.
function mbLinkPreview(look, ours) {
  "use strict";
  var before = window.__mbLink;
  if (before) before.end(); // the same page again: Back, or the setting turned on

  var LINK = "a[href], area[href]";
  var DELAY = 80; // passing over links shows nothing
  var MARGIN = 8;
  var host = null;
  var box = null;
  var link = null; // under the pointer, or with the keyboard focus
  var at = null; // where on the page that is
  var timer = 0;
  var shown = false;
  var onRight = false;

  function listen(add, list) {
    list.forEach(function (l) {
      window[add ? "addEventListener" : "removeEventListener"](l[0], l[1], { capture: true, passive: true });
    });
  }

  // The link around what an event is about, also from inside a component.
  function linkOf(e) {
    var node = e.composedPath()[0];
    while (node && node.closest) {
      var found = node.closest(LINK);
      if (found) return found;
      node = node.getRootNode().host;
    }
    return null;
  }

  function address(a) {
    var href = a.href;
    if (href && typeof href === "object") { // in a drawing
      try { href = new URL(href.baseVal, document.baseURI).href; } catch (_) { href = ""; }
    }
    if (typeof href !== "string" || (ours && window.MB && window.MB.isInternal(href))) return "";
    return href;
  }

  function css(node, rules) {
    rules.split(";").forEach(function (rule) {
      var colon = rule.indexOf(":");
      if (colon > 0) node.style.setProperty(rule.slice(0, colon).trim(), rule.slice(colon + 1).trim(), "important");
    });
  }

  function paint() {
    css(box, "color:" + look.text + ";background:" + look.bg + ";border:1px solid " + look.line);
  }

  function make() {
    host = document.createElement("div");
    host.setAttribute("aria-hidden", "true");
    css(host, "all:initial;position:fixed;left:0;right:0;bottom:0;height:0;z-index:2147483647;pointer-events:none;contain:layout style;display:none");
    box = document.createElement("div");
    css(box, "all:initial;position:absolute;bottom:" + MARGIN + "px;box-sizing:border-box;padding:3px 9px;border-radius:6px;" +
      "max-width:min(50vw - 24px, 640px);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;" +
      "font:12px/18px system-ui, 'Segoe UI', sans-serif;direction:ltr;unicode-bidi:isolate;left:" + MARGIN + "px");
    paint();
    // Closed: the styles of the page don't reach it.
    host.attachShadow({ mode: "closed" }).appendChild(box);
  }

  // Out of the way of what is pointed at, when that is in its corner.
  function aside(e) {
    at = e;
    var right = e.clientY > window.innerHeight - 48 && e.clientX < box.offsetWidth + 4 * MARGIN;
    if (right === onRight) return;
    onRight = right;
    css(box, right ? "left:auto;right:" + MARGIN + "px" : "right:auto;left:" + MARGIN + "px");
  }

  function show() {
    timer = 0;
    var href = link && link.isConnected ? address(link) : "";
    if (!href) return hide();
    if (!host) make();
    var room = Math.min(window.innerWidth / 2 - 24, 640) - 20;
    box.textContent = mbLinkText(href, Math.max(Math.floor(room / 6.5), 12));
    if (!host.isConnected) document.documentElement.appendChild(host);
    if (!shown) {
      shown = true;
      css(host, "display:block");
      listen(true, WHILE_SHOWN);
    }
    aside(at);
  }

  function hide() {
    clearTimeout(timer);
    timer = 0;
    link = null;
    if (!shown) return;
    shown = false;
    css(host, "display:none");
    listen(false, WHILE_SHOWN);
  }

  function follow(next, where) {
    if (next === link) return;
    if (!next) return hide();
    link = next;
    at = where;
    if (shown) return show();
    clearTimeout(timer);
    timer = setTimeout(show, DELAY);
  }

  function over(e) {
    if (!e.isTrusted || e.pointerType === "touch") return;
    follow(linkOf(e), e);
  }

  function out(e) {
    if (!e.relatedTarget) hide(); // left the page
  }

  function focused(e) {
    var target = e.isTrusted ? linkOf(e) : null;
    if (!target || !target.matches(":focus-visible")) return;
    var place = target.getBoundingClientRect();
    follow(target, { clientX: place.left, clientY: place.bottom });
  }

  // The link can still be there when the scrolling ends: the next movement tells.
  function scrolled() {
    hide();
    window.removeEventListener("pointermove", moved, true);
    window.addEventListener("pointermove", moved, { capture: true, passive: true, once: true });
  }

  function moved(e) {
    over(e);
  }

  var ALWAYS = [["pointerover", over], ["pointerout", out], ["focusin", focused], ["focusout", hide]];
  var WHILE_SHOWN = [["pointermove", aside], ["scroll", scrolled], ["visibilitychange", hide], ["pagehide", hide]];
  listen(true, ALWAYS);

  Object.defineProperty(window, "__mbLink", {
    configurable: true,
    value: {
      look: function (next) {
        look = next;
        if (box) paint();
      },
      end: function () {
        hide();
        listen(false, ALWAYS);
        window.removeEventListener("pointermove", moved, true);
        if (host) host.remove();
        delete window.__mbLink;
      },
    },
  });
}
