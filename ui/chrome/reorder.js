// Where a dragged tab of the strip lands, and how its neighbours move aside for it. Pure: the strip
// hands over what it shows, in its order and along its axis, and gets numbers back.
(function () {
  "use strict";

  // An item: { start, size, crossStart, crossSize, pinned, chip, group, collapsed }.
  // `chip`: the group whose name this is. `group`: the group of a tab. Both null otherwise.

  // The part of a group's name, from each of its ends, that a pointer passes to go by it. Between the
  // two parts a dropped tab goes into the group, and the name stays where it is.
  var EDGE = 0.2;
  // How far past its own place, in parts of its size, the last tab of a group goes to leave it, and
  // how far into a group's end another tab has to go to join it.
  var LEAVE = 0.25, JOIN = -0.15;

  function center(item) { return item.start + item.size / 2; }

  // How many of `others` are pinned: they stay before all the rest.
  function pinnedIn(others) {
    var n = 0;
    while (n < others.length && others[n].pinned) n++;
    return n;
  }

  // Where each item stands when the dragged one is number `slot` among the others: what it moves by.
  function shifts(items, from, slot) {
    var lead = items.map(function (item, i) {
      return i ? item.start - items[i - 1].start - items[i - 1].size : 0;
    });
    var gap = items.length > 1 ? lead[items.length - 1] : 0;
    var order = items.map(function (_, i) { return i; });
    order.splice(from, 1);
    order.splice(slot, 0, from);
    var at = items[0].start, moved = [];
    order.forEach(function (i, place) {
      at += place ? (i ? lead[i] : gap) : 0;
      moved[i] = at - items[i].start;
      at += items[i].size;
    });
    return moved;
  }

  // The dragged tab is `items[from]` and has been moved by `delta`. `pointer` and `cross` are where
  // the pointer is, along the strip and across it.
  function place(items, from, delta, pointer, cross) {
    var dragged = items[from];
    var others = items.filter(function (_, i) { return i !== from; });
    var pinned = pinnedIn(others);
    var lowest = dragged.pinned ? 0 : pinned, highest = dragged.pinned ? pinned : others.length;
    var start = dragged.start + delta, end = start + dragged.size;
    // A tab makes room as soon as the dragged one covers half of it.
    var slot = Math.min(Math.max(from, lowest), highest);
    while (delta > 0 && slot < highest) {
      var next = others[slot];
      if (next.chip !== null ? pointer <= next.start + next.size * (1 - EDGE) : end <= center(next)) break;
      slot++;
    }
    while (delta < 0 && slot > lowest) {
      var last = others[slot - 1];
      if (last.chip !== null ? pointer >= last.start + last.size * EDGE : start >= center(last)) break;
      slot--;
    }
    var moved = shifts(items, from, slot);
    var found = { slot: slot, shifts: moved, group: null, onChip: null };
    if (dragged.pinned) return found;

    // On the name of a group, where it stands now.
    items.forEach(function (item, i) {
      if (item.chip === null || i === from) return;
      var at = item.start + moved[i];
      if (pointer >= at + item.size * EDGE && pointer <= at + item.size * (1 - EDGE)
          && cross >= item.crossStart - 8 && cross <= item.crossStart + item.crossSize + 8) found.onChip = item.chip;
    });
    if (found.onChip !== null) {
      found.group = found.onChip;
      return found;
    }
    var left = slot ? others[slot - 1] : null, right = others[slot] || null;
    var before = left === null ? null : left.chip !== null ? left.chip : left.group;
    var after = right === null || right.chip !== null ? null : right.group;
    if (before === null) return found;
    if (before === after) {
      found.group = before;
    } else if (left.chip === null || !left.collapsed) {
      // At the end of a group, in or out by how far it was pushed.
      var past = (start - dragged.start - moved[from]) / dragged.size;
      if (past <= (dragged.group === before ? LEAVE : JOIN)) found.group = before;
    }
    return found;
  }

  window.MBReorder = { place: place, shifts: shifts };
})();
