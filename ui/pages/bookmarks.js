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
  var activeFolder = "all"; // "all" | "unfiled" | numeric folder id
  var text = "";
  var editing = null; // url of the bookmark being edited
  var refuseAddress = null; // says in its row why the new address was not saved
  var editingFolderId = null;
  var counts = null; // bookmarks per folder, kept from the last unfiltered list
  var loaded = false;
  var isPrivate = false;
  var renderedText = "";
  // Removed here. A list from before that can still be on its way: it would bring the row back.
  var gone = new Set();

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

  // Once for many changes in a row: the whole list comes each time.
  var soon = 0;
  function refreshSoon() {
    clearTimeout(soon);
    soon = setTimeout(function () {
      requestFolders();
      request();
    }, 200);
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

  function countFolders() {
    counts = { all: items.length, unfiled: 0, byId: {} };
    items.forEach(function (b) {
      if (b.folderId == null) {
        counts.unfiled += 1;
        return;
      }
      counts.byId[b.folderId] = (counts.byId[b.folderId] || 0) + 1;
    });
    // A folder counts what is in the folders inside it too. The deepest ones are last.
    flattenedFolders().reverse().forEach(function (entry) {
      var f = entry.folder;
      if (f.parentId != null) counts.byId[f.parentId] = (counts.byId[f.parentId] || 0) + (counts.byId[f.id] || 0);
    });
  }

  // The folders inside the one that is open, as rows over its bookmarks.
  function foldersInside() {
    if (text || typeof activeFolder !== "number") return [];
    return flattenedFolders().filter(function (entry) { return entry.folder.parentId === activeFolder; });
  }

  function openFolder(id) {
    activeFolder = id;
    closeEditors();
    render();
  }

  function insideRow(folder) {
    var item = L.button("list-row folder-inside", null, function () { openFolder(folder.id); });
    item.appendChild(L.icon("folder"));
    item.appendChild(el("span", "row-title", folder.name));
    item.appendChild(el("span", "row-meta", String(counts.byId[folder.id] || 0)));
    return item;
  }

  function filteredItems() {
    if (text) return items; // Search spans all folders cleanly.
    if (activeFolder === "all") return items;
    if (activeFolder === "unfiled") {
      return items.filter(function (b) { return b.folderId == null; });
    }
    return items.filter(function (b) { return b.folderId === activeFolder; });
  }

  function folderRow(id, label, icon, count, depth) {
    var active = activeFolder === id && !text;
    var rowEl = el("div", "folder-row" + (active ? " active" : ""));
    var btn = L.button("folder-btn" + (depth ? " folder-indent-" + depth : ""), null, function () { openFolder(id); });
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
    var scrolled = folderListEl.scrollTop;
    folderListEl.textContent = "";
    folderListEl.appendChild(out);
    folderListEl.scrollTop = scrolled;
    labelNewFolder();
  }

  // A new folder goes into the one that is open: the button and the field say so.
  function openFolderName() {
    var open = folders.find(function (f) { return f.id === activeFolder; });
    return open && !text ? open.name : null;
  }

  function labelNewFolder() {
    var name = openFolderName();
    var label = name === null ? MB.t("bookmarks.newFolder") : MB.t("bookmarks.newFolderIn", { name: name });
    $("new-folder-label").textContent = label;
    newFolderToggle.title = label;
    newFolderName.placeholder = name === null ? MB.t("bookmarks.folderNamePlaceholder") : label;
    newFolderName.setAttribute("aria-label", label);
  }

  function openNewFolderForm() {
    newFolderForm.hidden = false;
    newFolderToggle.hidden = true;
    newFolderName.value = "";
    newFolderName.focus();
  }
  newFolderToggle.addEventListener("click", openNewFolderForm);

  // "#new-folder", "#new-folder=7" and "#rename-folder=7" come from the menus of the bookmarks bar.
  function route() {
    var asked = /^#(new|rename)-folder(?:=(\d+))?$/.exec(location.hash);
    if (!asked || !loaded || isPrivate) return;
    history.replaceState(null, "", location.pathname);
    var id = Number(asked[2]), known = folders.some(function (f) { return f.id === id; });
    query.value = text = "";
    openFolder(known ? id : "all");
    if (asked[1] === "new") openNewFolderForm();
    else if (known) {
      editingFolderId = id;
      render();
    }
  }
  window.addEventListener("hashchange", route);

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
    var parentId = openFolderName() === null ? null : activeFolder;
    MB.send({ cmd: "createBookmarkFolder", name: name, parentId: parentId });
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
    input.setAttribute("aria-label", MB.t("bookmarks.name"));
    var fields = el("div", "edit-fields");
    var address = addressField(bookmark.url, fields);
    fields.prepend(input);
    item.appendChild(fields);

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
      if (address.value.trim() !== bookmark.url) {
        // The row closes when the answer says that the address was saved.
        MB.send({ cmd: "renameBookmark", url: bookmark.url, title: input.value, address: address.value });
        return;
      }
      var title = input.value.trim();
      MB.send({ cmd: "renameBookmark", url: bookmark.url, title: title });
      items.forEach(function (b) { if (b.url === bookmark.url) b.title = title; });
      done();
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        done();
      }
    });
    address.addEventListener("keydown", function (e) {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      cancel.click();
    });
    setTimeout(function () {
      input.focus();
      input.select();
    }, 0);
    return item;
  }

  function addressField(url, fields) {
    var address = el("input", "field");
    address.type = "text";
    address.inputMode = "url";
    address.spellcheck = false;
    address.maxLength = 16384;
    address.value = url;
    address.setAttribute("aria-label", MB.t("bookmarks.address"));
    var error = el("p", "field-error");
    error.setAttribute("role", "alert");
    refuseAddress = function (text) {
      error.textContent = text;
      address.classList.toggle("invalid", !!text);
      if (text) {
        address.setAttribute("aria-invalid", "true");
        address.focus();
      } else address.removeAttribute("aria-invalid");
    };
    address.addEventListener("input", function () { refuseAddress(""); });
    fields.append(address, error);
    return address;
  }

  function row(bookmark, selectTemplate) {
    if (editing === bookmark.url) return editRow(bookmark);
    var item = el("div", "list-row");
    item.dataset.url = bookmark.url;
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
      gone.add(bookmark.url);
      item.remove();
      renderFolders();
      if (!list.querySelector(".list-row")) renderList();
    }));
    item.appendChild(actions);
    return item;
  }

  MB.dragRows(list, ".list-row[data-url]", false, function (row, target, after) {
    MB.send({ cmd: "placeBookmark", url: row.dataset.url, nextTo: target.dataset.url, after: after });
  });

  function renderList() {
    renderedText = text;
    list.textContent = "";
    var visible = filteredItems();
    var inside = foldersInside();
    if (visible.length || inside.length) {
      var card = el("div", "card list-card");
      inside.forEach(function (entry) { card.appendChild(insideRow(entry.folder)); });
      var template = folders.length ? folderSelectTemplate() : null;
      visible.forEach(function (b) { card.appendChild(row(b, template)); });
      list.appendChild(card);
    }
    empty.hidden = !loaded || visible.length > 0 || inside.length > 0;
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
    } else if (msg.type === "bookmarkEdited" && editing) {
      if (msg.error) return refuseAddress(msg.error);
      editing = null;
      requestFolders();
      request();
    } else if (msg.type === "bookmarks") {
      var nextItems = Array.isArray(msg.items) ? msg.items : [];
      if (gone.size) {
        var there = new Set(nextItems.map(function (b) { return b.url; }));
        gone.forEach(function (url) { if (!there.has(url)) gone.delete(url); });
        nextItems = nextItems.filter(function (b) { return !gone.has(b.url); });
      }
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
      route();
    } else if (msg.type === "bookmarksChanged") {
      refreshSoon();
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
