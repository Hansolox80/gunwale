// The page of the Time Machine: a saved page in its frame, and two of them against each other.
// Text, links and names come from websites: always textContent, never HTML.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;

  // Rows on the screen at once, more as the end comes near.
  var ROWS = 300;
  // Before each line, as in Markdown.
  var MARKS = { 1: "#", 2: "##", 3: "###", 4: "####", 5: "#####", 6: "######", l: "-", q: ">", r: "|" };

  function t(key, vars) { return MB.t("timeMachine." + key, vars); }
  function many(key, n) { return MB.plural("timeMachine." + key, n); }

  // Draw `items` a part at a time: a page can have thousands of lines.
  function inParts(box, items, draw) {
    var at = 0;
    var more = el("div", "tm-more");
    var watch = new IntersectionObserver(function (seen) {
      if (seen.some(function (s) { return s.isIntersecting; })) add();
    }, { rootMargin: "600px" });
    function add() {
      var part = document.createDocumentFragment();
      for (var end = Math.min(items.length, at + ROWS); at < end; at++) part.appendChild(draw(items[at], at));
      box.insertBefore(part, more);
      if (at < items.length) return;
      watch.disconnect();
      more.remove();
    }
    box.appendChild(more);
    add();
    if (at < items.length) watch.observe(more);
  }

  // ---------- A saved page ----------

  // The page as wide as it was when it was saved, made smaller to fit. The frame runs no script:
  // whatever happens in it is done from here.
  function frame(snapshot, onOpen) {
    var box = framed(snapshot, "allow-same-origin", "/view/" + snapshot.id);
    var view = box.firstChild;
    view.addEventListener("load", function () {
      var page = inside(view);
      if (!page) return;
      page.addEventListener("click", function (e) {
        // The function of our page: a form in the saved one can have a field named `closest`.
        var link = e.target !== page && Element.prototype.closest.call(e.target, "a");
        if (!link) return;
        e.preventDefault();
        if (link.dataset.to) onOpen(link.dataset.to);
      }, true);
      if (box.onready) box.onready();
    });
    return box;
  }

  // `rights`: never `allow-scripts` together with `allow-same-origin`. A page with both can take its
  // sandbox off.
  function framed(snapshot, rights, address) {
    var box = el("div", "tm-frame");
    var view = document.createElement("iframe");
    var wide = Math.max(320, snapshot.width || 1280);
    view.setAttribute("sandbox", rights);
    view.title = snapshot.title || snapshot.url;
    view.style.width = wide + "px";
    view.src = address;
    box.appendChild(view);
    var fit = new ResizeObserver(function () {
      if (!box.isConnected) return fit.disconnect();
      var scale = Math.min(1, box.clientWidth / wide);
      view.style.transform = "scale(" + scale + ")";
      view.style.height = box.clientHeight / scale + "px";
      view.style.marginLeft = Math.max(0, (box.clientWidth - wide * scale) / 2) + "px";
    });
    fit.observe(box);
    return box;
  }

  // The same page with its scripts. It has no origin: nothing here can look into it, nor it in here.
  function running(snapshot, address) { return framed(snapshot, "allow-scripts allow-forms", address); }

  function inside(view) {
    try { return view.contentDocument; } catch (_) { return null; }
  }

  function scroller(box) {
    var page = inside(box.firstChild);
    return page && page.scrollingElement;
  }

  // Both pages show the same height. WebKit tells nothing about a frame without scripts, so there
  // the place is looked up while the pointer is over them.
  function scrollTogether(stage, a, b) {
    var last = [0, 0];
    var over = false;
    function follow() {
      var ea = scroller(a), eb = scroller(b);
      if (!ea || !eb) return;
      if (Math.abs(ea.scrollTop - last[0]) > 1) eb.scrollTop = ea.scrollTop;
      else if (Math.abs(eb.scrollTop - last[1]) > 1) ea.scrollTop = eb.scrollTop;
      last = [ea.scrollTop, eb.scrollTop];
    }
    function look() {
      if (!over || !stage.isConnected) return;
      follow();
      requestAnimationFrame(look);
    }
    [a, b].forEach(function (box) {
      box.onready = function () {
        var page = inside(box.firstChild);
        var tells = false;
        page.addEventListener("tm", function () { tells = true; }, { once: true });
        page.dispatchEvent(new Event("tm"));
        if (tells) return page.addEventListener("scroll", follow, { passive: true });
        stage.addEventListener("pointerenter", function () { over = true; look(); });
        stage.addEventListener("pointerleave", function () { over = false; });
      };
    });
  }

  // ---------- Text ----------

  function line(cls, sign, kind, words) {
    var row = el("span", "tm-text" + (cls ? " " + cls : "") + (kind >= "1" && kind <= "6" ? " head" : ""));
    if (sign) row.appendChild(el("span", "sign", sign));
    if (MARKS[kind]) row.appendChild(el("span", "mark", MARKS[kind] + " "));
    if (typeof words === "string") {
      row.appendChild(document.createTextNode(words));
    } else {
      words.forEach(function (w) {
        row.appendChild(w[1] ? document.createTextNode(w[0]) : el("mark", null, w[0]));
      });
    }
    return row;
  }

  function number(n) { return el("span", "num", n || ""); }

  function gap(row, onAll) {
    var b = L.button("tm-gap", many("linesEqual", row[1]), onAll);
    b.title = t("showAll");
    return b;
  }

  function unified(rows, onAll) {
    var out = [];
    rows.forEach(function (r) {
      if (r[0] === 4) {
        out.push([2, r[1], r[3], r[4]], [3, r[2], r[3], r[5]]);
      } else out.push(r);
    });
    return [out, function (r) {
      if (r[0] === 1) return gap(r, onAll);
      var row = el("div", "tm-row " + ["same", "", "removed", "added"][r[0]]);
      if (r[0] === 0) row.append(number(r[1]), number(r[2]), line("", " ", r[3], r[4]));
      else if (r[0] === 2) row.append(number(r[1]), number(), line("", "−", r[2], r[3]));
      else row.append(number(), number(r[1]), line("", "+", r[2], r[3]));
      return row;
    }];
  }

  // What was removed stands beside what came at that place.
  function split(rows, onAll) {
    var out = [];
    var gone = [], came = [];
    function flush() {
      for (var i = 0; i < Math.max(gone.length, came.length); i++) out.push([5, gone[i], came[i]]);
      gone = [];
      came = [];
    }
    rows.forEach(function (r) {
      if (r[0] === 2) gone.push([r[1], r[2], r[3]]);
      else if (r[0] === 3) came.push([r[1], r[2], r[3]]);
      else {
        flush();
        out.push(r[0] === 4 ? [5, [r[1], r[3], r[4]], [r[2], r[3], r[5]]] : r);
      }
    });
    flush();
    function side(cell, cls, sign) {
      return cell ? [number(cell[0]), line(cls, sign, cell[1], cell[2])] : [number(), el("span", "tm-text none")];
    }
    return [out, function (r) {
      if (r[0] === 1) return gap(r, onAll);
      var row = el("div", "tm-row two");
      if (r[0] === 0) row.append(number(r[1]), line("", " ", r[3], r[4]), number(r[2]), line("", " ", r[3], r[4]));
      else row.append.apply(row, side(r[1], "removed", "−").concat(side(r[2], "added", "+")));
      return row;
    }];
  }

  // ---------- Links and pictures ----------

  var SIGNS = { added: "+", removed: "−", changed: "~" };

  function badge(is) {
    var b = el("span", "tm-sign " + is, SIGNS[is]);
    b.title = t(is);
    b.setAttribute("aria-label", b.title);
    return b;
  }

  function linkRow(link) {
    var row = el("div", "tm-change");
    var text = el("div", "row-text");
    text.appendChild(el("span", "row-title", link.text || link.url));
    if (link.wasText != null) text.appendChild(el("span", "row-detail was", link.wasText || link.url));
    text.appendChild(el("span", "row-detail tm-mono", link.url));
    if (link.wasUrl) text.appendChild(el("span", "row-detail tm-mono was", link.wasUrl));
    row.append(badge(link.is), text);
    return row;
  }

  function picture(image, cls) {
    var box = el("span", "tm-thumb" + (cls ? " " + cls : ""));
    if (image.file) {
      var img = new Image();
      img.alt = image.alt || "";
      img.loading = "lazy";
      img.decoding = "async";
      img.src = "/blob/" + image.file;
      box.appendChild(img);
    } else {
      box.appendChild(el("span", "none", t("imageNotSaved")));
    }
    return box;
  }

  function imageRow(image) {
    var row = el("div", "tm-change");
    var shown = el("div", "tm-thumbs");
    if (image.was) shown.appendChild(picture(image.was, "was"));
    shown.appendChild(picture(image));
    var text = el("div", "row-text");
    text.appendChild(el("span", "row-title", image.alt || nameOf(image.url)));
    text.appendChild(el("span", "row-detail tm-mono", image.url || ""));
    row.append(badge(image.is), shown, text);
    return row;
  }

  function nameOf(url) {
    var name = String(url || "").split(/[?#]/)[0].split("/").pop();
    try { return decodeURIComponent(name) || t("image"); } catch (_) { return name || t("image"); }
  }

  // ---------- Two snapshots ----------

  // Chosen once and kept while the page is open.
  var how = { shows: "text", split: true, all: false, visual: "side" };

  function choice(name, value, options, onChange) {
    var group = el("div", "segmented");
    group.setAttribute("role", "radiogroup");
    options.forEach(function (o) {
      var label = el("label");
      var input = el("input");
      input.type = "radio";
      input.name = name;
      input.value = o;
      input.checked = o === value;
      input.addEventListener("change", function () { onChange(o); });
      label.append(input, el("span", null, t(name + "." + o)));
      group.appendChild(label);
    });
    return group;
  }

  // "+24 lines · −9 lines · 4 links changed · 1 image removed"
  function summary(data) {
    var box = el("p", "tm-sum tm-mono");
    function add(cls, text) {
      if (box.childNodes.length) box.appendChild(document.createTextNode(" · "));
      box.appendChild(el("span", cls, text));
    }
    if (data.added) add("plus", "+" + many("lines", data.added));
    if (data.removed) add("minus", "−" + many("lines", data.removed));
    [["links", data.linkCounts], ["images", data.imageCounts]].forEach(function (kind) {
      ["added", "changed", "removed"].forEach(function (is) {
        if (kind[1][is]) add("", many(kind[0] + "." + is, kind[1][is]));
      });
    });
    if (!box.childNodes.length) add("", t("noChanges"));
    return box;
  }

  function showText(box, data, again) {
    if (!data.added && !data.removed && !how.all) {
      box.appendChild(el("p", "list-empty", t("sameText")));
      return;
    }
    var table = el("div", "tm-diff" + (how.split ? " two" : ""));
    var drawn = (how.split ? split : unified)(data.rows, function () { how.all = true; again(); });
    inParts(table, drawn[0], drawn[1]);
    box.appendChild(table);
    if (data.cut) box.appendChild(el("p", "notice-box", t("cut")));
  }

  function showLists(box, data) {
    [["links", linkRow], ["images", imageRow]].forEach(function (kind) {
      var part = el("section", "tm-part");
      part.appendChild(el("h2", null, t(kind[0] + "Title")));
      var list = el("div", "card list-card");
      if (data[kind[0]].length) inParts(list, data[kind[0]], kind[1]);
      else list.appendChild(el("p", "tm-nothing", t(kind[0] + "Same")));
      part.appendChild(list);
      box.appendChild(part);
    });
  }

  function showPages(box, data, page) {
    var stage = el("div", "tm-visual " + how.visual);
    var a = frame(data.a, page.open), b = frame(data.b, page.open);
    function half(box, name) {
      var part = el("figure");
      part.append(el("figcaption", null, t(name)), box);
      return part;
    }
    if (how.visual === "side") {
      stage.append(half(a, "before"), half(b, "after"));
    } else {
      stage.append(a, b);
      if (how.visual === "divider") stage.appendChild(divider(stage, b));
      else stage.appendChild(flip(stage));
    }
    box.appendChild(stage);
    scrollTogether(stage, a, b);
  }

  function flip(stage) {
    var b = L.button("btn tm-flip", null, function () { show(!stage.classList.contains("first")); });
    function show(first) {
      stage.classList.toggle("first", first);
      b.textContent = t(first ? "before" : "after");
      b.setAttribute("aria-pressed", String(first));
    }
    b.title = t("flip");
    show(false);
    return b;
  }

  function divider(stage, after) {
    var handle = el("div", "tm-divider");
    var at = 50;
    function put(next) {
      at = Math.min(100, Math.max(0, next));
      handle.style.left = at + "%";
      after.style.clipPath = "inset(0 0 0 " + at + "%)";
      handle.setAttribute("aria-valuenow", String(Math.round(at)));
    }
    handle.tabIndex = 0;
    handle.setAttribute("role", "slider");
    handle.setAttribute("aria-label", t("divider"));
    handle.setAttribute("aria-valuemin", "0");
    handle.setAttribute("aria-valuemax", "100");
    handle.addEventListener("pointerdown", function (e) {
      if (e.button) return;
      e.preventDefault();
      handle.focus();
      handle.setPointerCapture(e.pointerId);
      stage.classList.add("dragging");
    });
    handle.addEventListener("pointermove", function (e) {
      if (!stage.classList.contains("dragging")) return;
      var room = stage.getBoundingClientRect();
      put((e.clientX - room.left) / room.width * 100);
    });
    ["pointerup", "pointercancel"].forEach(function (end) {
      handle.addEventListener(end, function () { stage.classList.remove("dragging"); });
    });
    handle.addEventListener("keydown", function (e) {
      var step = { ArrowLeft: -2, ArrowRight: 2, Home: -100, End: 100 }[e.key];
      if (!step) return;
      e.preventDefault();
      e.stopPropagation();
      put(at + step);
    });
    put(50);
    return handle;
  }

  // `page`: what the page gives: `ask`, `open`, `label(snapshot)`, `now(id, button)`, `pick(a, b)`.
  // `others`: the snapshots of the same page, newest first.
  function compare(box, a, b, others, page) {
    var bar = el("div", "tm-tools");
    function pick(name, value, onPick) {
      var label = el("label", "tm-pick");
      var select = el("select", "field");
      others.forEach(function (s) {
        var o = el("option", null, page.label(s));
        o.value = s.id;
        select.appendChild(o);
      });
      select.value = value;
      select.addEventListener("change", function () { onPick(Number(select.value)); });
      label.append(el("span", null, t(name)), select);
      return label;
    }
    if (a) {
      bar.append(
        pick("before", a, function (id) { page.pick(id, b); }),
        pick("after", b, function (id) { page.pick(a, id); })
      );
    }
    var now = L.button("btn", t("compareNow"), function () { page.now(b, now); });
    bar.appendChild(now);
    box.appendChild(bar);
    if (!a) {
      box.appendChild(el("p", "list-empty", t("noOther")));
      return;
    }

    var second = el("div", "tm-tools");
    var body = el("div", "tm-body");
    var head = el("div", "tm-sums");
    box.append(head, second, body);

    function options() {
      second.textContent = "";
      second.appendChild(choice("shows", how.shows, ["text", "visual", "lists"], function (v) {
        how.shows = v;
        options();
        load();
      }));
      if (how.shows === "text") {
        second.appendChild(choice("layout", how.split ? "split" : "unified", ["split", "unified"], function (v) {
          how.split = v === "split";
          draw();
        }));
        var only = el("label", "tm-check");
        var check = el("input", "check");
        check.type = "checkbox";
        check.checked = !how.all;
        check.addEventListener("change", function () { how.all = !check.checked; load(); });
        only.append(check, el("span", null, t("onlyChanges")));
        second.appendChild(only);
      } else if (how.shows === "visual") {
        second.appendChild(choice("visual", how.visual, ["side", "flip", "divider"], function (v) {
          how.visual = v;
          draw();
        }));
      }
    }

    var data = null;
    var asked = 0;
    function load() {
      var mine = ++asked;
      page.ask("compare", { a: a, b: b, all: how.all }, function (answer) {
        if (mine !== asked || !box.isConnected) return;
        data = answer;
        draw();
      });
    }
    function draw() {
      head.textContent = body.textContent = "";
      if (!data) {
        body.appendChild(el("p", "list-empty", MB.t("pages.readFailed")));
        return;
      }
      head.appendChild(summary(data));
      if (how.shows === "text") showText(body, data, function () { options(); load(); });
      else if (how.shows === "lists") showLists(body, data);
      else showPages(body, data, page);
    }
    options();
    load();
  }

  window.MBCompare = { compare: compare, frame: frame, running: running, inParts: inParts, picture: picture, nameOf: nameOf, choice: choice };
})();
