// Search in Settings. The sections stay in their inert <template>s: the texts come
// from the keys in the markup, and the index only lives while there is something in
// the search field.
(function () {
  "use strict";

  var TEXT = "[data-title], [data-label], [data-i18n], option, [data-search]";

  // Accents, case, "ё", ligatures and repeated spaces make no difference. "й" is a letter
  // of its own, not an "и" with an accent.
  function normalize(text) {
    return String(text)
      .normalize("NFD")
      .toLowerCase()
      .replace(/и\u0306/g, "й")
      .replace(/[\u0300-\u036f]/g, "")
      .replace(/œ/g, "oe")
      .replace(/æ/g, "ae")
      .replace(/[’ʼ]/g, "'")
      .replace(/\s+/g, " ")
      .trim();
  }

  // Rows and groups of a section in the order of the markup, the same before and after
  // the section is mounted.
  function places(root) {
    return Array.prototype.slice.call(root.querySelectorAll("[data-title], [data-label]"));
  }

  // One entry for the section and one for each group and row:
  // { section, place, title, heading, text, group, name }; `place` is -1 for the section.
  function build(sections, t) {
    var entries = [];

    function say(key) {
      return key.indexOf(".") === -1 ? key : t(key);
    }

    sections.forEach(function (s) {
      var nodes = places(s.root);
      var words = nodes.map(function () { return []; });
      var own = [];

      function add(node, text) {
        var owner = node.closest("[data-label]") || node.closest("[data-title]");
        var at = nodes.indexOf(owner);
        (at === -1 ? own : words[at]).push(text);
      }

      s.root.querySelectorAll(TEXT).forEach(function (node) {
        var data = node.dataset;
        if (data.i18n) add(node, t(data.i18n));
        else if (node.tagName === "OPTION") add(node, node.textContent);
        ["hint", "note"].forEach(function (kind) { if (data[kind]) add(node, t(data[kind])); });
        if (data.options) {
          data.options.split(" ").forEach(function (pair) { add(node, say(pair.slice(pair.indexOf("=") + 1))); });
        }
        if (data.search) data.search.split(" ").forEach(function (key) { add(node, t(key)); });
      });

      var name = normalize(s.title);
      entries.push({ section: s.id, place: -1, title: s.title, heading: name, text: normalize(own.join(" ")), group: "", name: name });
      nodes.forEach(function (node, i) {
        var group = node.closest("[data-title]");
        var title = t(node.dataset.label || node.dataset.title);
        entries.push({
          section: s.id,
          place: i,
          title: title,
          heading: normalize(title),
          text: normalize(words[i].join(" ")),
          group: group && group !== node ? normalize(t(group.dataset.title)) : "",
          name: name,
        });
      });
    });
    return entries;
  }

  // Lower is better; -1 when the word isn't there.
  function rank(entry, word) {
    var at = entry.heading.indexOf(word);
    if (at === 0) return 0;
    if (at > 0) return /[\s("'\-]/.test(entry.heading[at - 1]) ? 1 : 2;
    if (entry.text.indexOf(word) !== -1) return 4;
    // The heading of its group or section helps a longer search, but isn't a match of the row.
    return entry.group.indexOf(word) !== -1 || entry.name.indexOf(word) !== -1 ? 9 : -1;
  }

  // Every word has to be there, at least one in the entry's own text.
  function find(entries, query) {
    var words = normalize(query).split(" ").filter(Boolean);
    if (!words.length) return [];
    var found = [];
    entries.forEach(function (entry, order) {
      var ranks = words.map(function (word) { return rank(entry, word); });
      var best = Math.min.apply(null, ranks);
      if (best === -1 || best === 9) return;
      found.push({ entry: entry, order: order, score: ranks.reduce(function (sum, r) { return sum + r; }, 0) });
    });
    found.sort(function (a, b) { return a.score - b.score || a.order - b.order; });

    // The same title in the same section is one place for the reader.
    var seen = {};
    return found.map(function (f) { return f.entry; }).filter(function (entry) {
      var key = entry.section + "\n" + entry.heading;
      return seen[key] ? false : (seen[key] = true);
    });
  }

  window.MBSettingsSearch = { normalize: normalize, places: places, build: build, find: find };
})();
