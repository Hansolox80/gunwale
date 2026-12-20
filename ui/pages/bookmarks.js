// Bookmarks page: instant search, rename in place, remove.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var $ = function (id) { return document.getElementById(id); };

  var list = $("list");
  var empty = $("empty");
  var query = $("query");

  var items = [];
  var text = "";
  var editing = null; // url of the bookmark being renamed
  var loaded = false;

  L.initPage("bookmarks");
  var pages = MB.meta.pages || {};
  var importExportLink = $("import-export-link");
  if (importExportLink && pages.settings) {
    importExportLink.href = pages.settings + "#migration";
  }

  var CLOSE_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/></svg>';
  var EDIT_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="m10.6 3.2 2.2 2.2-7 7H3.6v-2.2Z"/></svg>';

  function request() {
    MB.send({ cmd: "getBookmarks", query: text });
  }

  function sameBookmarks(a, b) {
    if (a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i].url !== b[i].url || a[i].title !== b[i].title || a[i].favicon !== b[i].favicon) {
        return false;
      }
    }
    return true;
  }

  function iconButton(svg, titleKey, onClick) {
    var b = el("button", "row-action");
    b.type = "button";
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.innerHTML = svg;
    b.addEventListener("click", onClick);
    return b;
  }

  function editRow(bookmark) {
    var item = el("form", "list-row editing");
    item.appendChild(L.siteIcon(bookmark.url, bookmark.title, bookmark.favicon));
    var input = el("input", "field");
    input.type = "text";
    input.spellcheck = false;
    input.value = bookmark.title || "";
    input.setAttribute("aria-label", MB.t("bookmarks.rename"));
    item.appendChild(input);

    var cancel = el("button", "btn ghost", MB.t("bookmarks.cancel"));
    cancel.type = "button";
    cancel.addEventListener("click", function () {
      editing = null;
      render();
    });
    var save = el("button", "btn primary", MB.t("bookmarks.save"));
    save.type = "submit";
    item.appendChild(cancel);
    item.appendChild(save);

    item.addEventListener("submit", function (e) {
      e.preventDefault();
      var title = input.value.trim();
      if (title) {
        MB.send({ cmd: "renameBookmark", url: bookmark.url, title: title });
        bookmark.title = title;
      }
      editing = null;
      render();
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        editing = null;
        render();
      }
    });
    setTimeout(function () {
      input.focus();
      input.select();
    }, 0);
    return item;
  }

  function row(bookmark) {
    if (editing === bookmark.url) return editRow(bookmark);
    var item = el("div", "list-row");
    var href = L.safeHref(bookmark.url);
    var link = el(href ? "a" : "span", "row-main");
    if (href) link.href = href;
    link.appendChild(L.siteIcon(bookmark.url, bookmark.title, bookmark.favicon));
    var texts = el("span", "row-text");
    texts.appendChild(el("span", "row-title", bookmark.title || bookmark.url));
    texts.appendChild(el("span", "row-detail", bookmark.url.replace(/^https?:\/\/(www\.)?/i, "")));
    link.appendChild(texts);
    item.appendChild(link);

    item.appendChild(iconButton(EDIT_ICON, "bookmarks.rename", function () {
      editing = bookmark.url;
      render();
    }));
    item.appendChild(iconButton(CLOSE_ICON, "bookmarks.remove", function () {
      MB.send({ cmd: "removeBookmark", url: bookmark.url });
      items = items.filter(function (b) { return b.url !== bookmark.url; });
      render();
    }));
    return item;
  }

  function render() {
    list.textContent = "";
    if (items.length) {
      var card = el("div", "card list-card");
      items.forEach(function (b) { card.appendChild(row(b)); });
      list.appendChild(card);
    }
    empty.hidden = !loaded || items.length > 0;
    empty.textContent = text ? MB.t("bookmarks.noResults") : MB.t("bookmarks.empty");
  }

  query.addEventListener("input", L.debounce(function () {
    text = query.value.trim();
    request();
  }, 90));

  query.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && query.value) {
      e.stopPropagation();
      query.value = "";
      text = "";
      request();
    }
  });

  window.mbOnLocaleChange = function () {
    document.title = MB.t("bookmarks.title");
    var navLinks = document.querySelectorAll("#page-nav a");
    ["history", "bookmarks", "downloads", "settings"].forEach(function (name, i) {
      if (navLinks[i]) navLinks[i].textContent = MB.t("pages." + name);
    });
    render();
  };

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }
    if (msg.type === "state") {
      MB.applyAppearance(msg.appearance);
    } else if (msg.type === "bookmarks") {
      var nextItems = Array.isArray(msg.items) ? msg.items : [];
      var unchanged = loaded && sameBookmarks(items, nextItems);
      items = nextItems;
      loaded = true;
      if (editing && !items.some(function (b) { return b.url === editing; })) {
        editing = null;
        unchanged = false;
      }
      if (!unchanged) render();
    } else if (msg.type === "bookmarksChanged") {
      if (!editing) request();
    }
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden && !editing) request();
  });

  MB.send({ cmd: "getState" });
  request();
})();
