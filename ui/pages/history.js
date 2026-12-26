// History page: visits grouped by day, instant search, remove entries.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var $ = function (id) { return document.getElementById(id); };

  var list = $("list");
  var empty = $("empty");
  var more = $("more");
  var query = $("query");

  var entries = [];
  var text = "";
  var hasMore = false;
  var loading = false;
  var isPrivate = false;
  var lastDay = null; // { key, card } of the last group on the page

  function request(offset) {
    loading = true;
    MB.send({ cmd: "getHistory", query: text, offset: offset });
  }

  function updateFooter() {
    var none = entries.length === 0;
    empty.hidden = !none || loading;
    empty.textContent = MB.t(isPrivate ? "history.private" : text ? "history.noResults" : "history.empty");
    more.hidden = !hasMore || none;
  }

  function remove(entry, item) {
    MB.send({ cmd: "deleteHistory", url: entry.url });
    entries = entries.filter(function (e) { return e.url !== entry.url; });
    var card = item.parentNode;
    item.remove();
    if (!card.children.length) {
      card.parentNode.remove();
      if (lastDay && lastDay.card === card) lastDay = null;
    }
    updateFooter();
  }

  function row(entry) {
    var item = el("div", "list-row");
    var href = L.safeHref(entry.url);
    var link = el(href ? "a" : "span", "row-main");
    if (href) link.href = href;
    link.appendChild(L.siteIcon(entry.url, entry.title, entry.favicon));
    var texts = el("span", "row-text");
    texts.appendChild(el("span", "row-title", entry.title || entry.url));
    texts.appendChild(el("span", "row-detail", MB.hostOf(entry.url) || entry.url));
    link.appendChild(texts);
    item.appendChild(link);
    item.appendChild(el("span", "row-meta", L.timeLabel(entry.lastVisit)));
    item.appendChild(L.iconButton("close", "history.remove", function () { remove(entry, item); }));
    return item;
  }

  function append(batch) {
    var out = document.createDocumentFragment();
    batch.forEach(function (entry) {
      var key = L.dayKey(entry.lastVisit);
      if (!lastDay || lastDay.key !== key) {
        var group = el("section", "list-group");
        group.appendChild(el("h2", "list-group-title", L.dayLabel(entry.lastVisit)));
        lastDay = { key: key, card: el("div", "card list-card") };
        group.appendChild(lastDay.card);
        out.appendChild(group);
      }
      lastDay.card.appendChild(row(entry));
    });
    list.appendChild(out);
  }

  function render() {
    list.textContent = "";
    lastDay = null;
    append(entries);
    updateFooter();
  }

  L.initPage("history", render, function (msg) {
    if (msg.type === "state") {
      isPrivate = !!msg.isPrivate;
      query.disabled = isPrivate;
      updateFooter();
      return;
    }
    if (msg.type !== "history" || (msg.query || "") !== text) return; // not an older search
    var items = Array.isArray(msg.entries) ? msg.entries : [];
    hasMore = !!msg.more;
    loading = false;
    if (msg.offset > 0 && entries.length > 0) {
      entries = entries.concat(items);
      append(items);
      updateFooter();
    } else {
      entries = items;
      render();
    }
  });

  var pages = MB.meta.pages || {};
  if (pages.settings) $("clear-link").href = pages.settings + "#privacy";

  L.bindSearch(query, function (value) {
    text = value;
    request(0);
  });
  more.addEventListener("click", function () {
    if (!loading) request(entries.length);
  });

  // Refresh when the tab comes back into view.
  document.addEventListener("visibilitychange", function () {
    if (!document.hidden && !query.value) request(0);
  });

  MB.send({ cmd: "getState" });
  request(0);
  query.focus();
})();
