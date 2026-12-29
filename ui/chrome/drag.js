/* Dragging a tab: along the strip, out of the window, and into the strip of another window. strip.js has
   the numbers. Away from the strip the tab leaves this page where Rust can follow the pointer
   (`state.followsDrags`): Rust draws the picture of the tab, and asks the strip under it to make room,
   which can be ours again (`over`). Elsewhere this page keeps the pointer and says where the tab was
   dropped. Only `transform` moves here: the strip is measured once and laid out when it is over. */
(function () {
  "use strict";

  var GAP = 2; // between two items, as in styles.css
  var STARTS = 6; // a hand that clicks moves a little too
  var LEAVES = 28; // from the strip, before the tab leaves it
  var NEARS = 12; // the picture of the page is asked for: it takes a moment
  var SPLIT_EDGE = 72;
  var SCROLL_EDGE = 28;
  var ANSWER = 400; // the new order comes from Rust, long before that
  // The small window that follows the pointer: as wide as this, and as high as its title and its page.
  var WIDTH = 300;
  var HEAD = 36;
  var BODY = 188;

  window.mbDrag = function (page) {
    var els = page.els;
    var strip = els.tabs;
    var drag = null; // the tab that the pointer holds in this page
    var out = null; // ours, while Rust has it
    var room = null; // the place that is open for a tab that Rust brings
    var parting = null; // the one of a tab that went on, until the others have closed the gap
    var calm = 0;

    function vertical() {
      return page.isVertical();
    }

    function tabOf(id) {
      var tabs = page.state() ? page.state().tabs : [];
      return tabs.find(function (t) { return t.id === id; }) || null;
    }

    // ---------------------------------------------------------------- the strip

    function scroller() {
      return vertical() ? strip.parentNode : strip;
    }

    function scrolled() {
      return vertical() ? scroller().scrollTop : strip.scrollLeft;
    }

    function shift(el, by) {
      el.style.transform = by ? (vertical() ? "translateY(" : "translateX(") + by + "px)" : "";
    }

    // Everything where the layout has it, at once.
    function still() {
      clearTimeout(calm);
      strip.classList.remove("reordering");
      Array.prototype.forEach.call(strip.children, function (el) { el.style.transform = ""; });
      els.newTab.style.transform = "";
    }

    // From now on what moves glides there.
    function flowing() {
      void strip.offsetWidth; // what was set until now applies without a transition
      strip.classList.add("reordering");
    }

    function calmLater() {
      clearTimeout(calm);
      calm = setTimeout(function () {
        if (drag || out || room) return;
        still();
        strip.querySelectorAll(".settling").forEach(function (el) { el.classList.remove("settling"); });
      }, ANSWER);
    }

    // The strip with nothing moved. `el` has its place in the layout, and the others are measured as if
    // it weren't there.
    function measure(el) {
      var along = vertical();
      var box = el.getBoundingClientRect();
      var at = {
        el: el,
        start: along ? box.top : box.left,
        size: along ? box.height : box.width,
        scrolled: scrolled(),
        items: [],
        before: 0,
      };
      var step = at.size + GAP;
      var passed = false;
      Array.prototype.forEach.call(strip.children, function (child) {
        if (child === el) {
          passed = true;
          at.before = at.items.length;
          return;
        }
        if (child.hidden) return;
        var r = child.getBoundingClientRect();
        var tab = child.dataset.id === undefined ? null : tabOf(Number(child.dataset.id));
        var group = tab ? tab.groupId : Number(child.dataset.groupId);
        at.items.push({
          el: child,
          kind: tab ? "tab" : "chip",
          id: tab ? tab.id : null,
          group: group == null ? null : group,
          pinned: !!(tab && tab.pinned),
          collapsed: child.classList.contains("collapsed"),
          start: (along ? r.top : r.left) - (passed ? step : 0),
          size: along ? r.height : r.width,
        });
      });
      return at;
    }

    // Make room in front of the item `slot`, or none with `null`.
    function makeRoom(at, slot) {
      var step = at.size + GAP;
      at.items.forEach(function (item, i) {
        shift(item.el, (slot !== null && i >= slot ? step : 0) - (i >= at.before ? step : 0));
      });
      if (!vertical()) shift(els.newTab, slot === null ? -step : 0);
    }

    function lookFor(at, moving) {
      moving.size = at.size;
      moving.gap = GAP;
      moving.lead = window.mbStrip.clamp(at.items, moving, moving.lead);
      return window.mbStrip.place(at.items, moving);
    }

    function indexFor(at, slot, id) {
      return window.mbStrip.indexOf(page.state().tabs, at.items, slot, id);
    }

    function markChips(join) {
      page.chips.forEach(function (chip, group) { chip.classList.toggle("drop-target", group === join); });
    }

    // The tab shows the group that it would be in.
    function wear(el, place) {
      el.classList.toggle("joins", place.join !== null);
      el.classList.toggle("in-group", place.group !== null);
      if (place.group === null) delete el.dataset.groupColor;
      else el.dataset.groupColor = page.groupColor(place.group);
      markChips(place.join);
    }

    // ---------------------------------------------------------------- held in this page

    function isOutside(x, y) {
      var bar = (vertical() ? els.sidebar : strip).getBoundingClientRect();
      var beside = x < -LEAVES || x > window.innerWidth + LEAVES;
      if (!vertical()) return beside || y < bar.top - LEAVES || y > bar.bottom + LEAVES;
      return beside || x < bar.left - LEAVES || x > bar.right + LEAVES || y < -LEAVES || y > window.innerHeight + LEAVES;
    }

    // Each private window has a profile of its own: its tabs stay in it.
    function mayLeave() {
      return !page.state().isPrivate;
    }

    // Its place is gone at once: the strip is measured without it.
    function forget() {
      if (!parting) return;
      clearTimeout(parting.timer);
      parting.el.remove();
      parting = null;
    }

    function begin() {
      drag.moved = true;
      forget();
      still();
      drag.at = measure(drag.el);
      drag.el.classList.add("dragging");
    }

    function follow() {
      var at = drag.at;
      var tab = tabOf(drag.id);
      if (!tab) return;
      var pointer = (vertical() ? drag.y : drag.x) + scrolled() - at.scrolled;
      var moving = {
        pinned: !!tab.pinned,
        group: tab.groupId == null ? null : tab.groupId,
        lead: pointer - Math.min(drag.grab, at.size - 4),
      };
      var place = lookFor(at, moving);
      drag.place = place;
      makeRoom(at, place.join === null ? place.slot : null);
      shift(at.el, moving.lead - at.start);
      wear(at.el, place);
      var splits = page.state().appearance.allowDragSplit && drag.x >= window.innerWidth - SPLIT_EDGE &&
        page.splitPartner(drag) !== null;
      drag.splits = !!splits;
      els.splitDropCue.hidden = !splits;
      scrollAtEdge();
    }

    // Near its end a strip that is longer than its place goes on.
    function scrollAtEdge() {
      if (drag.scrolls) return;
      var box = scroller().getBoundingClientRect();
      var along = vertical();
      var x = along ? drag.y : drag.x;
      var by = x < (along ? box.top : box.left) + SCROLL_EDGE ? -7 : x > (along ? box.bottom : box.right) - SCROLL_EDGE ? 7 : 0;
      var spare = along ? scroller().scrollHeight - scroller().clientHeight : strip.scrollWidth - strip.clientWidth;
      if (!by || spare <= 1) return;
      var held = drag;
      held.scrolls = requestAnimationFrame(function () {
        held.scrolls = 0;
        if (drag !== held || held.dropped) return;
        var before = scrolled();
        if (along) scroller().scrollTop += by;
        else strip.scrollLeft += by;
        if (scrolled() !== before) follow();
      });
    }

    function down(e, id, el) {
      if (drag) stop();
      var box = el.getBoundingClientRect();
      var state = page.state();
      drag = {
        id: id,
        el: el,
        startX: e.clientX,
        startY: e.clientY,
        grabX: e.clientX - box.left,
        grabY: e.clientY - box.top,
        grab: vertical() ? e.clientY - box.top : e.clientX - box.left,
        prevActiveId: state.activeId,
        alone: state.tabs.length === 1,
        moved: false,
      };
    }

    function move(e) {
      if (!drag || drag.dropped) return;
      // The button was let go where this page didn't hear of it.
      if (e.buttons === 0) return stop();
      drag.x = e.clientX;
      drag.y = e.clientY;
      if (!drag.icon && page.state().followsDrags) drag.icon = readable(drag.el);
      var dx = drag.x - drag.startX;
      var dy = drag.y - drag.startY;
      if (drag.alone) {
        if (Math.abs(dx) < STARTS && Math.abs(dy) < STARTS) return;
        // There is nothing to move it past: it takes its window along.
        if (page.state().followsDrags && mayLeave()) return leave();
        drag = null;
        MB.send({ cmd: "windowDrag" });
        return;
      }
      if (!drag.moved && Math.abs(dx) < STARTS && Math.abs(dy) < STARTS) return;
      var away = mayLeave() && isOutside(drag.x, drag.y);
      if (away && page.state().followsDrags) return leave();
      var first = !drag.moved;
      if (first) begin();
      if (page.state().followsDrags && mayLeave() && !drag.near && Math.abs(vertical() ? dx : dy) > NEARS) {
        drag.near = true;
        var scale = window.devicePixelRatio || 1;
        MB.send({
          cmd: "prepareTabDrag",
          id: drag.id,
          width: Math.round(WIDTH * scale),
          height: Math.round(BODY * scale),
        });
      }
      drag.el.classList.toggle("leaving", away);
      if (away) {
        els.splitDropCue.hidden = true;
        makeRoom(drag.at, null);
        shift(drag.el, 0);
      } else {
        follow();
      }
      if (first) flowing();
    }

    // Returns the tab that was only clicked, and which one was active before.
    function up(e) {
      if (!drag || drag.dropped) return null;
      var held = drag;
      // The last move can have been far from here.
      var away = mayLeave() && isOutside(e.clientX, e.clientY);
      if (!held.moved && !away) {
        drag = null;
        return { id: held.id, prevActiveId: held.prevActiveId };
      }
      if (away) {
        stop();
        MB.send({ cmd: "dropTab", id: held.id, x: e.clientX, y: e.clientY });
        return null;
      }
      held.x = e.clientX;
      held.y = e.clientY;
      follow();
      els.splitDropCue.hidden = true;
      markChips(null);
      if (held.splits) {
        var partner = page.splitPartner(held);
        var first = partner === held.prevActiveId;
        stop();
        MB.send({
          cmd: "enterSplitView",
          primary: first ? partner : held.id,
          secondary: first ? held.id : partner,
          orientation: "horizontal",
        });
        return null;
      }
      settle(held);
      return null;
    }

    // The tab stays where it was dropped until the new order is there, and glides into its place.
    function settle(held) {
      var tab = tabOf(held.id);
      if (!tab) return stop();
      var place = held.place;
      var group = tab.groupId == null ? null : tab.groupId;
      var index = indexFor(held.at, place.slot, held.id);
      var now = page.state().tabs.indexOf(tab);
      if (place.join === null && place.group === group && index === now) return home();
      if (place.join !== null) MB.send({ cmd: "moveTabToGroup", id: held.id, groupId: place.join, index: null });
      else if (place.group !== group) MB.send({ cmd: "moveTabToGroup", id: held.id, groupId: place.group, index: index });
      else MB.send({ cmd: "moveTab", id: held.id, index: index });
      held.dropped = { group: place.group, index: place.join === null ? index : null };
      held.timer = setTimeout(function () { if (drag === held) home(); }, ANSWER);
    }

    function arrived(held) {
      var tab = tabOf(held.id);
      if (!tab) return true;
      var group = tab.groupId == null ? null : tab.groupId;
      var index = page.state().tabs.indexOf(tab);
      return group === held.dropped.group && (held.dropped.index === null || held.dropped.index === index);
    }

    // `el` glides from `lead` to the place that it has in the layout.
    function glide(el, lead) {
      var box = el.getBoundingClientRect();
      shift(el, lead - (vertical() ? box.top : box.left));
      el.classList.remove("dragging", "leaving", "joins");
      el.classList.add("settling");
      flowing();
      shift(el, 0);
      calmLater();
    }

    // Back to where everything was.
    function home() {
      var held = drag;
      drag = null;
      if (!held) return;
      clearTimeout(held.timer);
      els.splitDropCue.hidden = true;
      markChips(null);
      if (held.moved && held.el.isConnected) {
        held.el.classList.remove("dragging", "leaving", "joins");
        held.el.classList.add("settling");
        shift(held.el, 0);
        makeRoom(held.at, held.at.before);
        calmLater();
      }
      page.restyle();
    }

    // At once, without a way back.
    function stop() {
      var held = drag;
      drag = null;
      if (!held) return;
      clearTimeout(held.timer);
      els.splitDropCue.hidden = true;
      markChips(null);
      if (!held.moved) return;
      held.el.classList.remove("dragging", "leaving", "joins");
      still();
      page.restyle();
    }

    // ---------------------------------------------------------------- with Rust

    function leave() {
      var held = drag;
      if (!held.moved) begin();
      var look = held.alone ? drawTab(held.el, held) : drawLook(held.el, held);
      drag = null;
      els.splitDropCue.hidden = true;
      markChips(null);
      held.el.classList.remove("dragging", "joins");
      out = { id: held.id, alone: held.alone, at: held.at };
      if (held.alone) {
        still();
      } else {
        // The others close the gap.
        held.el.classList.add("away");
        flowing();
        makeRoom(held.at, null);
      }
      MB.send({ cmd: "tabDragOut", id: held.id, x: held.x, y: held.y, alone: held.alone, look: look });
    }

    // A tab is over the strip: `tab.x` and `tab.y` are where the pointer is, `tab.grab` how far it is from
    // the front edge of the tab. `tab.last`: it is dropped there, and Rust waits for the answer.
    function over(tab) {
      if (!page.state()) {
        if (tab.last) MB.send({ cmd: "tabPlace", index: null, group: null, last: true });
        return;
      }
      if (!room) openRoom(tab);
      room.tab = Object.assign({}, tab, { last: false });
      var ours = out && out.id === tab.id ? tabOf(tab.id) : null;
      var pointer = (vertical() ? tab.y : tab.x) + scrolled() - room.at.scrolled;
      var moving = {
        pinned: !!tab.pinned,
        group: ours && ours.groupId != null ? ours.groupId : null,
        lead: pointer - Math.min(vertical() ? room.at.size / 2 : tab.grab, room.at.size - 4),
      };
      var place = lookFor(room.at, moving);
      room.lead = moving.lead;
      var key = [place.slot, place.group, place.join].join();
      if (room.key === key && !tab.last) return;
      room.key = key;
      makeRoom(room.at, place.join === null ? place.slot : null);
      markChips(place.join);
      MB.send({
        cmd: "tabPlace",
        // The number of a tab from elsewhere can be one of ours too.
        index: place.join === null ? indexFor(room.at, place.slot, room.ours ? tab.id : null) : null,
        group: place.group,
        last: !!tab.last,
      });
    }

    function openRoom(tab) {
      // A tab that comes back at once gets a new one: two of them would make the others narrower.
      forget();
      still();
      var ours = out && out.id === tab.id ? page.tabs.get(tab.id) : null;
      var el = ours;
      if (!ours) {
        el = document.createElement("div");
        el.className = "tab room" + (tab.pinned ? " pinned" : "");
        el.setAttribute("aria-hidden", "true");
        strip.appendChild(el);
      }
      room = { id: tab.id, el: el, ours: !!ours, at: measure(el), key: "", lead: 0 };
      makeRoom(room.at, null);
      flowing();
    }

    // It went on to somewhere else.
    function left() {
      if (!room) return;
      var gone = room;
      room = null;
      markChips(null);
      makeRoom(gone.at, null);
      if (gone.ours) return;
      parting = {
        el: gone.el,
        timer: setTimeout(function () {
          forget();
          if (!room && !drag && !out) still();
        }, 200),
      };
    }

    // It was dropped on this strip. The next state has it in its place.
    function dropped() {
      if (room) room.dropped = true;
    }

    // Rust lets go of our tab: it was given up, or it is in its place already.
    function ended() {
      var was = out;
      out = null;
      if (room) left();
      if (!was || was.alone) return;
      var el = page.tabs.get(was.id);
      if (!el) return;
      el.classList.remove("away");
      el.classList.add("settling");
      makeRoom(was.at, was.at.before);
      calmLater();
    }

    // A tab of another window was dropped at this place, and is at the end so far. Not on the strip: it
    // stays there.
    function put(id, x, y) {
      var el = page.tabs.get(id);
      if (!el || drag || !page.state() || isOutside(x, y)) return;
      // Nothing made room for it while it was dragged: the place of the pointer alone decides.
      drag = { id: id, el: el, x: x, y: y, grab: 0, prevActiveId: null };
      begin();
      follow();
      flowing();
      els.splitDropCue.hidden = true;
      markChips(null);
      settle(drag);
    }

    // ---------------------------------------------------------------- new states

    // `draw` puts the tabs into the page as they are now. What is on its way goes on from there.
    function render(draw) {
      if (!(drag && drag.moved) && !out && !room) return draw();
      var along = vertical();
      var held = drag && drag.moved ? drag : null;
      var lead = 0;
      if (held) {
        var box = held.el.getBoundingClientRect();
        lead = along ? box.top : box.left;
      }
      var done = room && room.dropped ? room : null;
      still();
      if (done) {
        if (!done.ours) done.el.remove();
        room = null;
        markChips(null);
      }
      draw();
      if (held) {
        if (!held.el.isConnected) {
          clearTimeout(held.timer);
          els.splitDropCue.hidden = true;
          markChips(null);
          drag = null;
        } else if (held.dropped && arrived(held)) {
          clearTimeout(held.timer);
          drag = null;
          return glide(held.el, lead);
        } else {
          held.at = measure(held.el);
          follow();
          if (held.dropped) shift(held.el, lead - held.at.start);
          return flowing();
        }
      }
      if (done) {
        // One that comes from another window has a number of its own here, and is in front.
        var el = done.ours ? page.tabs.get(done.id) : strip.querySelector(".tab.active");
        if (out && done.ours) out = null;
        if (el) {
          el.classList.remove("away");
          return glide(el, done.lead);
        }
      }
      if (out && !page.tabs.has(out.id)) out = null;
      if (room && !room.ours) strip.appendChild(room.el);
      if (room && !room.el.isConnected) room = null;
      var kept = room || (out && !out.alone ? out : null);
      if (!kept) return;
      kept.at = measure(room ? room.el : page.tabs.get(out.id));
      if (out && !out.alone) page.tabs.get(out.id).classList.add("away");
      if (room) {
        // The pointer may rest, and other tabs have come or gone: its place has another number now.
        room.key = "";
        over(room.tab);
      } else {
        makeRoom(kept.at, null);
      }
      flowing();
    }

    // ---------------------------------------------------------------- the picture that follows the pointer

    var probe = null;
    function colour(name) {
      if (!probe) {
        probe = document.createElement("i");
        probe.hidden = true;
        document.body.appendChild(probe);
      }
      probe.style.color = "var(" + name + ")";
      return getComputedStyle(probe).color;
    }

    function canvasOf(width, height, scale) {
      var canvas = document.createElement("canvas");
      canvas.width = Math.round(width * scale);
      canvas.height = Math.round(height * scale);
      var g = canvas.getContext("2d");
      g.scale(scale, scale);
      return [canvas, g];
    }

    // As a canvas has it, whatever way the theme writes it: red, green and blue.
    function numbers(name) {
      var g = canvasOf(1, 1, 1)[1];
      g.fillStyle = colour(name);
      g.fillRect(0, 0, 1, 1);
      return Array.from(g.getImageData(0, 0, 1, 1).data.slice(0, 3));
    }

    function box(g, x, y, w, h, radius) {
      g.beginPath();
      g.roundRect(x, y, w, h, radius);
    }

    // The icons come from an address of their own. One that was asked for like this may be drawn into a
    // picture that leaves the page; the one in the strip would lock it.
    function readable(el) {
      var shown = el._icon.querySelector("img.ready");
      var img = new Image();
      if (!shown) return img;
      img.crossOrigin = "anonymous";
      img.src = shown.src;
      return img;
    }

    // The short `font` of a computed style is empty as soon as one part of it has no place there (ours has
    // `font-variant-numeric`), and a canvas would go on with a small one of its own.
    function fontOf(el) {
      var style = getComputedStyle(el);
      return [style.fontStyle, style.fontWeight, style.fontSize, style.fontFamily].join(" ");
    }

    // Icon and title, as the tab in the strip has them.
    function writeTitle(g, el, img, x, middle, width) {
      var icon = el._icon;
      var letter = icon.querySelector(".mono-letter");
      if (img && img.complete && img.naturalWidth) {
        g.drawImage(img, x, middle - 8, 16, 16);
      } else if (letter) {
        var look = getComputedStyle(icon);
        g.fillStyle = look.backgroundColor;
        box(g, x, middle - 8, 16, 16, 4);
        g.fill();
        g.fillStyle = look.color;
        g.font = fontOf(letter);
        g.textAlign = "center";
        g.textBaseline = "middle";
        g.fillText(letter.textContent, x + 8, middle + 0.5);
        g.textAlign = "start";
      } else {
        x -= 24;
        width += 24;
      }
      x += 24;
      width -= 24;
      var text = el._title.textContent;
      g.font = fontOf(el._title);
      g.textBaseline = "middle";
      g.fillStyle = colour("--text-primary");
      if (g.measureText(text).width > width) {
        var letters = Array.from(text.slice(0, 200));
        var low = 0;
        var high = letters.length;
        while (low < high) {
          var half = (low + high + 1) >> 1;
          if (g.measureText(letters.slice(0, half).join("") + "…").width <= width) low = half;
          else high = half - 1;
        }
        text = letters.slice(0, low).join("").trimEnd() + "…";
      }
      g.fillText(text, x, middle + 0.5);
    }

    function floating(g, blur) {
      g.shadowColor = "rgba(0, 0, 0, 0.38)";
      g.shadowBlur = blur;
      g.shadowOffsetY = blur / 3;
    }

    function flat(g) {
      g.shadowColor = "transparent";
    }

    function file(canvas) {
      return canvas.toDataURL("image/png").split(",")[1];
    }

    // The tab alone, for over a strip.
    function drawTab(el, held) {
      var scale = window.devicePixelRatio || 1;
      var margin = 12;
      var r = el.getBoundingClientRect();
      var width = Math.min(r.width, 220);
      var radius = Math.min(parseFloat(getComputedStyle(el).borderRadius) || 0, r.height / 2);
      var made = canvasOf(width + 2 * margin, r.height + 2 * margin, scale);
      var g = made[1];
      floating(g, margin * scale);
      g.fillStyle = colour("--bg-elevated");
      box(g, margin, margin, width, r.height, radius);
      g.fill();
      flat(g);
      g.strokeStyle = colour("--border-strong");
      g.lineWidth = 1;
      box(g, margin + 0.5, margin + 0.5, width - 1, r.height - 1, Math.max(0, radius - 0.5));
      g.stroke();
      if (el.classList.contains("pinned") && !vertical()) writeTitle(g, el, held.icon, margin + (width - 16) / 2, margin + r.height / 2, 24);
      else writeTitle(g, el, held.icon, margin + 9, margin + r.height / 2, width - 20);
      return {
        tab: file(made[0]),
        tabHot: [margin + Math.min(held.grabX, width - 8), margin + Math.min(held.grabY, r.height)].map(function (n) {
          return Math.round(n * scale);
        }),
        grab: Math.min(held.grabX, width - 8),
      };
    }

    // The tab with its page under it, for everywhere else: a small window. Its page is left out: Rust puts
    // `paper` there, and then the picture (`page`, with the round corners of the window).
    function drawLook(el, held) {
      var look = drawTab(el, held);
      var scale = window.devicePixelRatio || 1;
      var margin = 18;
      var width = WIDTH;
      var head = HEAD;
      var body = BODY;
      var made = canvasOf(width + 2 * margin, head + body + 2 * margin, scale);
      var g = made[1];
      floating(g, margin * scale);
      g.fillStyle = colour("--bg-elevated");
      box(g, margin, margin, width, head + body, 10);
      g.fill();
      flat(g);
      g.save();
      box(g, margin, margin, width, head + body, 10);
      g.clip();
      g.globalCompositeOperation = "destination-out";
      g.fillRect(margin, margin + head, width, body);
      g.restore();
      writeTitle(g, el, held.icon, margin + 12, margin + head / 2, width - 24);
      g.strokeStyle = colour("--border-strong");
      g.lineWidth = 1;
      box(g, margin + 0.5, margin + 0.5, width - 1, head + body - 1, 9.5);
      g.stroke();
      look.window = file(made[0]);
      look.windowHot = [margin + Math.min(held.grabX + 2, width - 12), margin + Math.min(held.grabY + 3, head)].map(function (n) {
        return Math.round(n * scale);
      });
      look.page = [margin, margin + head, width, body].map(function (n) { return Math.round(n * scale); });
      look.round = 10 * scale;
      look.paper = numbers("--bg-page");
      return look;
    }

    return {
      down: down,
      move: move,
      up: up,
      cancel: home,
      render: render,
      isHeld: function () { return !!(drag || out); },
      hasMoved: function () { return !!(drag && drag.moved); },
      over: over,
      left: left,
      dropped: dropped,
      ended: ended,
      put: put,
    };
  };
})();
