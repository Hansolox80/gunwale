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
  var counts = null; // bookmarks per folder, kept from the last unfiltered list
  var loaded = false;
  var isPrivate = false;
  var renderedText = "";

  function request() {
    MB.send({ cmd: "getBookmarks", query: text });
  }

  // While a name is being changed the lists stay as they are: drawing them again would throw away
  // what was typed. What came meanwhile shows when the editor closes.
  function isEditing() {
    return editing !== null || editingFolderId !== null;
  }

  function closeEditors() {
    editing = editingFolderId = null;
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

  function countFolders() {
    var toolbar = toolbarFolderIds();
    counts = { all: items.length, toolbar: 0, unfiled: 0, byId: {} };
    items.forEach(function (b) {
      if (b.folderId == null) {
        counts.unfiled += 1;
        return;
      }
      counts.byId[b.folderId] = (counts.byId[b.folderId] || 0) + 1;
      if (toolbar[b.folderId]) counts.toolbar += 1;
    });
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

  function folderRow(id, label, icon, count, depth) {
    var active = activeFolder === id && !text;
    var rowEl = el("div", "folder-row" + (active ? " active" : ""));
    var btn = L.button("folder-btn" + (depth ? " folder-indent-" + depth : ""), null, function () {
      activeFolder = id;
      closeEditors();
      render();
    });
    if (active) btn.setAttribute("aria-current", "true");
    btn.appendChild(L.icon(icon));
    btn.appendChild(el("span", "folder-label", label));
    btn.appendChild(el("span", "folder-count", String(count || 0)));
    rowEl.appendChild(btn);
    return rowEl;
  }

  // First click arms the button, a second one within 4 seconds deletes.
  function deleteFolderButton(folder) {
    var timer = null;
    var btn = L.iconButton("trash", "bookmarks.deleteFolder", function () {
      if (!timer) {
        btn.classList.add("confirm");
        btn.title = MB.t("bookmarks.deleteFolderConfirm");
        btn.setAttribute("aria-label", btn.title);
        timer = setTimeout(function () {
          timer = null;
          btn.classList.remove("confirm");
          btn.title = MB.t("bookmarks.deleteFolder");
          btn.setAttribute("aria-label", btn.title);
        }, 4000);
        return;
      }
      clearTimeout(timer);
      MB.send({ cmd: "deleteBookmarkFolder", id: folder.id });
      folders = folders.filter(function (x) { return x.id !== folder.id; });
      items.forEach(function (b) { if (b.folderId === folder.id) b.folderId = null; });
      if (activeFolder === folder.id) activeFolder = "all";
      render();
      refreshSoon();
    });
    return btn;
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
    function done() {
      closeEditors();
      render();
    }
    var cancel = L.button("btn ghost", MB.t("bookmarks.cancel"), done);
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
        folders.forEach(function (f) { if (f.id === folder.id) f.name = nextName; });
        refreshSoon();
      }
      done();
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") {
        e.preventDefault();
        done();
      }
    });
    setTimeout(function () {
      input.focus();
      input.select();
    }, 0);
    return form;
  }

  function renderFolders() {
    if (!text || !counts) countFolders();
    var out = document.createDocumentFragment();
    out.appendChild(folderRow("all", MB.t("bookmarks.allBookmarks"), "bookmark", counts.all));
    var bar = MB.t("bookmarks.toolbarFolder");
    // The bar that came from another browser takes the place of ours: two rows would say the same.
    var imported = folders.some(function (f) { return f.isToolbar && f.parentId == null && f.name === bar; });
    if (!imported) out.appendChild(folderRow("toolbar", bar, "folder", counts.toolbar));
    out.appendChild(folderRow("unfiled", MB.t("bookmarks.unfiled"), "inbox", counts.unfiled));
    flattenedFolders().forEach(function (entry) {
      var f = entry.folder;
      if (editingFolderId === f.id) {
        out.appendChild(buildFolderEditRow(f));
        return;
      }
      var rowEl = folderRow(f.id, f.name, "folder", counts.byId[f.id], entry.depth);
      var actions = el("div", "folder-row-actions");
      actions.appendChild(L.iconButton("edit", "bookmarks.renameFolder", function () {
        closeEditors();
        editingFolderId = f.id;
        render();
      }));
      actions.appendChild(deleteFolderButton(f));
      rowEl.appendChild(actions);
      out.appendChild(rowEl);
    });
    folderListEl.textContent = "";
    folderListEl.appendChild(out);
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

  // One list of folders, built once per render and cloned into every row.
  function folderSelectTemplate() {
    var sel = el("select", "row-folder-select");
    sel.title = MB.t("bookmarks.moveToFolder");
    sel.setAttribute("aria-label", sel.title);
    sel.appendChild(new Option(MB.t("bookmarks.noFolder"), ""));
    flattenedFolders().forEach(function (entry) {
      sel.appendChild(new Option("\u2003".repeat(entry.depth) + entry.folder.name, String(entry.folder.id)));
    });
    return sel;
  }

  function folderSelect(template, bookmark) {
    var sel = template.cloneNode(true);
    sel.value = bookmark.folderId == null ? "" : String(bookmark.folderId);
    sel.addEventListener("change", function () {
      bookmark.folderId = sel.value === "" ? null : Number(sel.value);
      MB.send({ cmd: "moveBookmarkToFolder", url: bookmark.url, folderId: bookmark.folderId });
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

    function done() {
      closeEditors();
      render();
    }
    var cancel = L.button("btn ghost", MB.t("bookmarks.cancel"), done);
    var save = el("button", "btn primary", MB.t("bookmarks.save"));
    save.type = "submit";
    item.appendChild(cancel);
    item.appendChild(save);

    item.addEventListener("submit", function (e) {
      e.preventDefault();
      var title = input.value.trim();
      if (title) {
        MB.send({ cmd: "renameBookmark", url: bookmark.url, title: title });
        items.forEach(function (b) { if (b.url === bookmark.url) b.title = title; });
      }
      done();
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        done();
      }
    });
    setTimeout(function () {
      input.focus();
      input.select();
    }, 0);
    return item;
  }

  function row(bookmark, selectTemplate) {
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

    if (selectTemplate) item.appendChild(folderSelect(selectTemplate, bookmark));

    var actions = el("span", "row-actions");
    actions.appendChild(L.iconButton("edit", "bookmarks.rename", function () {
      closeEditors();
      editing = bookmark.url;
      render();
    }));
    actions.appendChild(L.removeButton("bookmarks.remove", function () {
      MB.send({ cmd: "removeBookmark", url: bookmark.url });
      items = items.filter(function (b) { return b.url !== bookmark.url; });
      if (text) counts.all -= 1;
      render();
    }));
    item.appendChild(actions);
    return item;
  }

  function renderList() {
    renderedText = text;
    list.textContent = "";
    var visible = filteredItems();
    if (visible.length) {
      var card = el("div", "card list-card");
      var template = folders.length ? folderSelectTemplate() : null;
      visible.forEach(function (b) { card.appendChild(row(b, template)); });
      list.appendChild(card);
    }
    empty.hidden = !loaded || visible.length > 0;
    empty.textContent = MB.t(
      isPrivate ? "bookmarks.private" : text ? "bookmarks.noResults" : items.length ? "bookmarks.emptyFolder" : "bookmarks.empty"
    );
  }

  function render() {
    renderFolders();
    renderList();
  }

  function relabel() {
    $("folder-rail").setAttribute("aria-label", MB.t("bookmarks.folders"));
    render();
  }

  L.initPage("bookmarks", relabel, function (msg) {
    if (msg.type === "state") {
      isPrivate = !!msg.isPrivate;
      query.disabled = isPrivate;
      $("folder-rail").hidden = isPrivate;
      renderList();
    } else if (msg.type === "bookmarkFolders") {
      var nextFoldersOnly = Array.isArray(msg.folders) ? msg.folders : [];
      if (!sameFolders(folders, nextFoldersOnly)) {
        folders = nextFoldersOnly;
        if (typeof activeFolder === "number" && !folders.some(function (f) { return f.id === activeFolder; })) {
          activeFolder = "all";
        }
        if (editingFolderId !== null && !folders.some(function (f) { return f.id === editingFolderId; })) closeEditors();
        if (!isEditing()) render();
      }
    } else if (msg.type === "bookmarks") {
      var nextItems = Array.isArray(msg.items) ? msg.items : [];
      var nextFolders = Array.isArray(msg.folders) ? msg.folders : folders;
      var unchanged = loaded && renderedText === text && sameBookmarks(items, nextItems) && sameFolders(folders, nextFolders);
      items = nextItems;
      folders = nextFolders;
      loaded = true;
      if (typeof activeFolder === "number" && !folders.some(function (f) { return f.id === activeFolder; })) {
        activeFolder = "all";
        unchanged = false;
      }
      if (editing !== null && !items.some(function (b) { return b.url === editing; })) {
        closeEditors();
        unchanged = false;
      }
      if (!unchanged && !isEditing()) render();
    } else if (msg.type === "bookmarksChanged") {
      requestFolders();
      request();
    }
  });

  $("folder-rail").setAttribute("aria-label", MB.t("bookmarks.folders"));
  var pages = MB.meta.pages || {};
  if (pages.settings) $("import-export-link").href = pages.settings + "#migration";

  L.bindSearch(query, function (value) {
    text = value;
    closeEditors();
    request();
  });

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
