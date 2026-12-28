/* The strip while a tab is dragged: where the tab would go, and how the others make room for it.
   Only numbers. app.js measures the page and moves what is in it. */
(function () {
  "use strict";

  /* `items`: the tabs and the names of the groups that show, in their order and along the strip, without
     the dragged tab and as if it had never been there:
       { kind: "tab" | "chip", id, group, pinned, collapsed, start, size }
     `moving`: the dragged tab:
       { size, gap, pinned, group: the one it is in now, lead: its front edge }
     All of it in pixels, from left to right, or from top to bottom in the sidebar. */

  // The items between which the tab may go: pinned tabs stay together, in front of the others.
  function range(items, moving) {
    var pinned = 0;
    while (pinned < items.length && items[pinned].pinned) pinned++;
    return moving.pinned ? [0, pinned] : [pinned, items.length];
  }

  function endOf(item) {
    return item.start + item.size;
  }

  // `lead`, but not beyond the places where the tab may go.
  function clamp(items, moving, lead) {
    var allowed = range(items, moving);
    if (!items.length) return lead;
    var first = items[allowed[0]];
    var least = first ? first.start : endOf(items[items.length - 1]) + moving.gap;
    var most = allowed[1] > allowed[0] ? endOf(items[allowed[1] - 1]) + moving.gap : least;
    return Math.max(least, Math.min(most, lead));
  }

  /* Returns { slot: the item it goes in front of, group: the one it is in then or null,
     join: the closed group that it is dropped on, or null }. An item gives way once the front edge of
     the tab has passed its middle, and takes its place back at the same point: nothing flickers. */
  function place(items, moving) {
    var allowed = range(items, moving);
    var slot = allowed[0];
    for (; slot < allowed[1]; slot++) {
      var item = items[slot];
      var past = moving.lead - (item.start + item.size / 2);
      if (item.kind === "chip" && item.collapsed) {
        // Its tabs can't be seen: an edge of the tab in the middle of the name means the group.
        if (Math.abs(past) <= item.size / 4) return { slot: slot + 1, group: item.group, join: item.group };
      }
      if (past <= 0) break;
    }
    return { slot: slot, group: groupAt(items, slot, moving), join: null };
  }

  function groupAt(items, slot, moving) {
    var before = slot > 0 ? items[slot - 1] : null;
    if (moving.pinned || !before || before.group == null) return null;
    var after = items[slot];
    if (after && after.kind === "tab" && after.group === before.group) return before.group;
    // Nothing goes to the end of a closed group, but what was there can stay.
    if (before.kind === "chip" && before.collapsed && moving.group !== before.group) return null;
    // The last place of the group is also the first one after it. The tab stays what it is until it
    // has gone a quarter of its size to the other side.
    var side = moving.group === before.group ? moving.size / 4 : -moving.size / 4;
    return moving.lead < endOf(before) + moving.gap + side ? before.group : null;
  }

  // The place among all tabs, also those that a closed group hides. `tabs`: all of them in their order,
  // with `id` and `groupId`.
  function indexOf(tabs, items, slot, movingId) {
    var at = new Map();
    var chips = new Map();
    items.forEach(function (item, i) {
      if (item.kind === "tab") at.set(item.id, i);
      else chips.set(item.group, i);
    });
    var index = 0;
    tabs.forEach(function (tab) {
      if (tab.id === movingId) return;
      var i = at.has(tab.id) ? at.get(tab.id) : chips.get(tab.groupId);
      if (i !== undefined && i < slot) index++;
    });
    return index;
  }

  window.mbStrip = { clamp: clamp, place: place, indexOf: indexOf };
})();
