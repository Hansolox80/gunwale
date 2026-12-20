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

  L.initPage("history");
  var pages = MB.meta.pages || {};
  if (pages.settings) $("clear-link").href = pages.settings + "#privacy";

  function request(offset) {
    loading = true;
    MB.send({ cmd: "getHistory", query: text, offset: offset });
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

    var remove = el("button", "row-action");
    remove.type = "button";
    remove.title = MB.t("history.remove");
    remove.setAttribute("aria-label", remove.title);
    remove.innerHTML = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/></svg>';
    remove.addEventListener("click", function () {
      MB.send({ cmd: "deleteHistory", url: entry.url });
      entries = entries.filter(function (e) { return e.url !== entry.url; });
      render();
    });
    item.appendChild(remove);
    return item;
  }

  function render() {
    list.textContent = "";
    var groupKey = null;
    var group = null;
    entries.forEach(function (entry) {
      var key = L.dayKey(entry.lastVisit);
      if (key !== groupKey) {
        groupKey = key;
        var section = el("section", "list-group");
        section.appendChild(el("h2", "list-group-title", L.dayLabel(entry.lastVisit)));
        group = el("div", "card list-card");
        section.appendChild(group);
        list.appendChild(section);
      }
      group.appendChild(row(entry));
    });
    var none = entries.length === 0;
    empty.hidden = !none || loading;
    empty.textContent = text ? MB.t("history.noResults") : MB.t("history.empty");
    more.hidden = !hasMore || none;
  }

  query.addEventListener("input", L.debounce(function () {
    text = query.value.trim();
    request(0);
  }, 90));

  query.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && query.value) {
      e.stopPropagation();
      query.value = "";
      text = "";
      request(0);
    }
  });

  more.addEventListener("click", function () {
    if (!loading) request(entries.length);
  });

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "state") {
      MB.applyAppearance(msg.appearance);
    } else if (msg.type === "history") {
      if ((msg.query || "") !== text) return; // an older search
      var items = Array.isArray(msg.entries) ? msg.entries : [];
      entries = msg.offset ? entries.concat(items) : items;
      hasMore = !!msg.more;
      loading = false;
      render();
    }
  };

  // Refresh when the tab comes back into view.
  document.addEventListener("visibilitychange", function () {
    if (!document.hidden && !query.value) request(0);
  });

  MB.send({ cmd: "getState" });
  request(0);
  query.focus();
})();
