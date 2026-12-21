// Bookmarks page: nested folder rail, instant search, rename, move, remove.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var $ = function (id) { return document.getElementById(id); };

  var folderListEl = $("folder-list");
  var newFolderToggle = $("new-folder-toggle");
  var newFolderForm = $("new-folder-form");
  var newFolderName = $("new-folder-name");
  var newFolderCancel = $("new-folder-cancel");
  var list = $("list");
  var empty = $("empty");
  var query = $("query");

  var items = [];
  var folders = [];
  var activeFolder = "all"; // "all" | "toolbar" | "unfiled" | numeric folder id
  var text = "";
  var editing = null; // url of the bookmark being renamed
  var editingFolderId = null;
  var armedDeleteFolderId = null;
  var armedDeleteTimer = null;
  var loaded = false;

  L.initPage("bookmarks");
  var pages = MB.meta.pages || {};
  var importExportLink = $("import-export-link");
  if (importExportLink && pages.settings) {
    importExportLink.href = pages.settings + "#migration";
  }

  var CLOSE_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/></svg>';
  var EDIT_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="m10.6 3.2 2.2 2.2-7 7H3.6v-2.2Z"/></svg>';
  var FOLDER_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="M2.2 4.3A1.1 1.1 0 0 1 3.3 3.2h3l1.2 1.5h5.2a1.1 1.1 0 0 1 1.1 1.1v5.9a1.1 1.1 0 0 1-1.1 1.1H3.3a1.1 1.1 0 0 1-1.1-1.1Z"/></svg>';
  var BOOKMARK_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="M4 2.5h8a.5.5 0 0 1 .5.5v10.5L8 10.6l-4.5 2.9V3a.5.5 0 0 1 .5-.5Z"/></svg>';
  var INBOX_ICON = '<svg class="icon" viewBox="0 0 16 16"><path d="M2.5 9.5 4 3.5h8l1.5 6v3a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1Z"/><path d="M2.5 9.5h3.2l1 1.5h2.6l1-1.5h3.2"/></svg>';

  function request() {
    MB.send({ cmd: "getBookmarks", query: text });
  }

  function requestFolders() {
    MB.send({ cmd: "getBookmarkFolders" });
  }

  function refreshSoon() {
    setTimeout(function () {
      requestFolders();
      request();
    }, 120);
  }

  function sameBookmarks(a, b) {
    if (a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (
        a[i].url !== b[i].url ||
        a[i].title !== b[i].title ||
        a[i].favicon !== b[i].favicon ||
        (a[i].folderId || null) !== (b[i].folderId || null)
      ) {
        return false;
      }
    }
    return true;
  }

  function sameFolders(a, b) {
    if (a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (
        a[i].id !== b[i].id ||
        a[i].name !== b[i].name ||
        (a[i].parentId || null) !== (b[i].parentId || null) ||
        !!a[i].isToolbar !== !!b[i].isToolbar ||
        a[i].position !== b[i].position
      ) {
        return false;
      }
    }
    return true;
  }

  function flattenedFolders() {
    var byParent = {};
    folders.forEach(function (f) {
      var key = f.parentId == null ? "root" : String(f.parentId);
      if (!byParent[key]) byParent[key] = [];
      byParent[key].push(f);
    });
    Object.keys(byParent).forEach(function (k) {
      byParent[k].sort(function (a, b) {
        if ((a.position || 0) !== (b.position || 0)) return (a.position || 0) - (b.position || 0);
        return (a.name || "").localeCompare(b.name || "");
      });
    });

    var out = [];
    var visited = {};

    function walk(parentKey, depth) {
      var children = byParent[parentKey] || [];
      children.forEach(function (f) {
        if (visited[f.id]) return;
        visited[f.id] = true;
        out.push({ folder: f, depth: Math.min(depth, 4) });
        walk(String(f.id), depth + 1);
      });
    }

    walk("root", 0);
    // Catch any orphaned folders (if a parent is missing).
    folders.forEach(function (f) {
      if (!visited[f.id]) {
        visited[f.id] = true;
        out.push({ folder: f, depth: 0 });
      }
    });
    return out;
  }

  function toolbarFolderIds() {
    var map = {};
    folders.forEach(function (f) {
      if (f.isToolbar) map[f.id] = true;
    });
    return map;
  }

  function folderCounts() {
    var counts = { all: items.length, toolbar: 0, unfiled: 0, byId: {} };
    var tb = toolbarFolderIds();
    items.forEach(function (b) {
      if (b.folderId == null) {
        counts.unfiled += 1;
      } else {
        counts.byId[b.folderId] = (counts.byId[b.folderId] || 0) + 1;
        if (tb[b.folderId]) counts.toolbar += 1;
      }
    });
    return counts;
  }

  function filteredItems() {
    if (text) return items; // Search spans all folders cleanly.
    if (activeFolder === "all") return items;
    if (activeFolder === "unfiled") {
      return items.filter(function (b) { return b.folderId == null; });
    }
    if (activeFolder === "toolbar") {
      var tb = toolbarFolderIds();
      return items.filter(function (b) { return b.folderId != null && tb[b.folderId]; });
    }
    return items.filter(function (b) { return b.folderId === activeFolder; });
  }

  function iconButton(svg, titleKey, onClick, extraClass) {
    var b = el("button", "row-action" + (extraClass ? " " + extraClass : ""));
    b.type = "button";
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.innerHTML = svg;
    b.addEventListener("click", onClick);
    return b;
  }

  function buildSpecialFolderRow(id, labelKey, svg, count) {
    var rowEl = el("div", "folder-row" + (activeFolder === id && !text ? " active" : ""));
    var btn = el("button", "folder-btn");
    btn.type = "button";
    var iconWrap = document.createElement("span");
    iconWrap.innerHTML = svg;
    btn.appendChild(iconWrap.firstChild);
    btn.appendChild(el("span", "folder-label", MB.t(labelKey)));
    btn.appendChild(el("span", "folder-count", String(count)));
    btn.addEventListener("click", function () {
      activeFolder = id;
      render();
    });
    rowEl.appendChild(btn);
    return rowEl;
  }

  function buildFolderEditRow(folder) {
    var form = el("form", "folder-inline-form");
    var input = el("input", "field");
    input.type = "text";
    input.maxLength = 64;
    input.value = folder.name || "";
    input.setAttribute("aria-label", MB.t("bookmarks.renameFolder"));
    form.appendChild(input);

    var acts = el("div", "folder-inline-actions");
    var cancel = el("button", "btn ghost", MB.t("bookmarks.cancel"));
    cancel.type = "button";
    cancel.addEventListener("click", function () {
      editingFolderId = null;
      renderFolders();
    });
    var save = el("button", "btn primary", MB.t("bookmarks.save"));
    save.type = "submit";
    acts.appendChild(cancel);
    acts.appendChild(save);
    form.appendChild(acts);

    form.addEventListener("submit", function (e) {
      e.preventDefault();
      var nextName = input.value.trim();
      if (nextName) {
        MB.send({ cmd: "renameBookmarkFolder", id: folder.id, name: nextName });
        folder.name = nextName;
        refreshSoon();
      }
      editingFolderId = null;
      render();
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") {
        e.preventDefault();
        editingFolderId = null;
        renderFolders();
      }
    });
    setTimeout(function () {
      input.focus();
      input.select();
    }, 0);
    return form;
  }

  function renderFolders() {
    folderListEl.textContent = "";
    var counts = folderCounts();

    folderListEl.appendChild(buildSpecialFolderRow("all", "bookmarks.allBookmarks", BOOKMARK_ICON, counts.all));
    folderListEl.appendChild(buildSpecialFolderRow("toolbar", "bookmarks.toolbarFolder", FOLDER_ICON, counts.toolbar));
    folderListEl.appendChild(buildSpecialFolderRow("unfiled", "bookmarks.unfiled", INBOX_ICON, counts.unfiled));

    var flat = flattenedFolders();
    if (flat.length) {
      folderListEl.appendChild(el("div", "folder-divider"));
    }

    flat.forEach(function (entry) {
      var f = entry.folder;
      if (editingFolderId === f.id) {
        folderListEl.appendChild(buildFolderEditRow(f));
        return;
      }
      var rowEl = el("div", "folder-row" + (activeFolder === f.id && !text ? " active" : ""));
      var btn = el("button", "folder-btn" + (entry.depth ? " folder-indent-" + entry.depth : ""));
      btn.type = "button";
      var iconWrap = document.createElement("span");
      iconWrap.innerHTML = FOLDER_ICON;
      btn.appendChild(iconWrap.firstChild);
      btn.appendChild(el("span", "folder-label", f.name));
      btn.appendChild(el("span", "folder-count", String(counts.byId[f.id] || 0)));
      btn.addEventListener("click", function () {
        activeFolder = f.id;
        render();
      });
      rowEl.appendChild(btn);

      var actions = el("div", "folder-row-actions");
      actions.appendChild(iconButton(EDIT_ICON, "bookmarks.renameFolder", function (e) {
        e.stopPropagation();
        editingFolderId = f.id;
        renderFolders();
      }));
      var isArmed = armedDeleteFolderId === f.id;
      actions.appendChild(iconButton(CLOSE_ICON, "bookmarks.deleteFolder", function (e) {
        e.stopPropagation();
        if (armedDeleteFolderId !== f.id) {
          armedDeleteFolderId = f.id;
          clearTimeout(armedDeleteTimer);
          armedDeleteTimer = setTimeout(function () {
            armedDeleteFolderId = null;
            renderFolders();
          }, 4000);
          renderFolders();
          return;
        }
        armedDeleteFolderId = null;
        clearTimeout(armedDeleteTimer);
        MB.send({ cmd: "deleteBookmarkFolder", id: f.id });
        folders = folders.filter(function (x) { return x.id !== f.id; });
        items.forEach(function (b) { if (b.folderId === f.id) b.folderId = null; });
        if (activeFolder === f.id) activeFolder = "all";
        render();
        refreshSoon();
      }, isArmed ? "confirm" : ""));
      rowEl.appendChild(actions);
      folderListEl.appendChild(rowEl);
    });
  }

  newFolderToggle.addEventListener("click", function () {
    newFolderForm.hidden = false;
    newFolderToggle.hidden = true;
    newFolderName.value = "";
    newFolderName.focus();
  });

  function closeNewFolderForm() {
    newFolderForm.hidden = true;
    newFolderToggle.hidden = false;
    newFolderName.value = "";
  }

  newFolderCancel.addEventListener("click", closeNewFolderForm);
  newFolderName.addEventListener("keydown", function (e) {
    if (e.key === "Escape") {
      e.preventDefault();
      closeNewFolderForm();
    }
  });

  newFolderForm.addEventListener("submit", function (e) {
    e.preventDefault();
    var name = newFolderName.value.trim();
    if (!name) return;
    var parentId = typeof activeFolder === "number" ? activeFolder : null;
    var isToolbar = activeFolder === "toolbar";
    MB.send({
      cmd: "createBookmarkFolder",
      name: name,
      parentId: parentId,
      isToolbar: isToolbar,
    });
    closeNewFolderForm();
    refreshSoon();
  });

  function buildFolderSelect(bookmark) {
    var sel = el("select", "row-folder-select");
    sel.setAttribute("aria-label", MB.t("bookmarks.moveToFolder"));
    sel.title = MB.t("bookmarks.moveToFolder");

    var noneOpt = document.createElement("option");
    noneOpt.value = "";
    noneOpt.textContent = MB.t("bookmarks.noFolder");
    sel.appendChild(noneOpt);

    flattenedFolders().forEach(function (entry) {
      var opt = document.createElement("option");
      opt.value = String(entry.folder.id);
      var prefix = "";
      for (var i = 0; i < entry.depth; i++) prefix += "  ";
      opt.textContent = prefix + entry.folder.name;
      sel.appendChild(opt);
    });

    sel.value = bookmark.folderId == null ? "" : String(bookmark.folderId);
    sel.addEventListener("change", function () {
      var nextId = sel.value === "" ? null : Number(sel.value);
      bookmark.folderId = nextId;
      MB.send({ cmd: "moveBookmarkToFolder", url: bookmark.url, folderId: nextId });
      render();
      refreshSoon();
    });
    return sel;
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
      renderList();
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
      renderList();
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        editing = null;
        renderList();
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

    if (folders.length) {
      item.appendChild(buildFolderSelect(bookmark));
    }

    item.appendChild(iconButton(EDIT_ICON, "bookmarks.rename", function () {
      editing = bookmark.url;
      renderList();
    }));
    item.appendChild(iconButton(CLOSE_ICON, "bookmarks.remove", function () {
      MB.send({ cmd: "removeBookmark", url: bookmark.url });
      items = items.filter(function (b) { return b.url !== bookmark.url; });
      render();
    }));
    return item;
  }

  function renderList() {
    list.textContent = "";
    var visible = filteredItems();
    if (visible.length) {
      var card = el("div", "card list-card");
      visible.forEach(function (b) { card.appendChild(row(b)); });
      list.appendChild(card);
    }
    empty.hidden = !loaded || visible.length > 0;
    empty.textContent = text ? MB.t("bookmarks.noResults") : MB.t("bookmarks.empty");
  }

  function render() {
    renderFolders();
    renderList();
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
    } else if (msg.type === "bookmarkFolders") {
      var nextFoldersOnly = Array.isArray(msg.folders) ? msg.folders : [];
      if (!sameFolders(folders, nextFoldersOnly)) {
        folders = nextFoldersOnly;
        if (typeof activeFolder === "number" && !folders.some(function (f) { return f.id === activeFolder; })) {
          activeFolder = "all";
        }
        render();
      }
    } else if (msg.type === "bookmarks") {
      var nextItems = Array.isArray(msg.items) ? msg.items : [];
      var nextFolders = Array.isArray(msg.folders) ? msg.folders : folders;
      var unchanged = loaded && sameBookmarks(items, nextItems) && sameFolders(folders, nextFolders);
      items = nextItems;
      folders = nextFolders;
      loaded = true;
      if (typeof activeFolder === "number" && !folders.some(function (f) { return f.id === activeFolder; })) {
        activeFolder = "all";
        unchanged = false;
      }
      if (editing && !items.some(function (b) { return b.url === editing; })) {
        editing = null;
        unchanged = false;
      }
      if (!unchanged) render();
    } else if (msg.type === "bookmarksChanged") {
      if (!editing && editingFolderId === null) {
        requestFolders();
        request();
      }
    }
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden && !editing && editingFolderId === null) {
      requestFolders();
      request();
    }
  });

  MB.send({ cmd: "getState" });
  requestFolders();
  request();
})();
