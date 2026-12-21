// Downloads page: this session's downloads (live progress) and earlier ones.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var $ = function (id) { return document.getElementById(id); };

  var list = $("list");
  var empty = $("empty");
  var clearList = $("clear-list");

  var items = [];
  var loaded = false;
  var rows = {}; // id -> { item, node }

  L.initPage("downloads");

  var ICONS = {
    file: '<svg class="icon" viewBox="0 0 16 16"><path d="M4.5 2.5h4.6l2.4 2.4v8.6h-7Z"/><path d="M9 2.5V5h2.5"/></svg>',
    folder: '<svg class="icon" viewBox="0 0 16 16"><path d="M2.5 4.5h4l1.3 1.4h5.7v6.6h-11Z"/></svg>',
    close: '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/></svg>',
  };

  function request() {
    MB.send({ cmd: "getDownloads" });
  }

  function iconButton(name, titleKey, onClick) {
    var b = el("button", "row-action");
    b.type = "button";
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.innerHTML = ICONS[name];
    b.addEventListener("click", onClick);
    return b;
  }

  function row(item) {
    var node = el("div", "list-row download");
    var lead = el("span", "file-icon");
    lead.innerHTML = ICONS.file;
    node.appendChild(lead);

    var texts = el("span", "row-text");
    var name = el("span", "row-title", item.fileName || "");
    texts.appendChild(name);
    var href = L.safeHref(item.url);
    var source = el(href ? "a" : "span", "row-detail", MB.hostOf(item.url) || item.url || "");
    if (href) {
      source.href = href;
      source.title = item.url;
    }
    texts.appendChild(source);
    if (item.state === "inProgress") {
      var bar = el("span", "progress");
      var fill = el("span");
      var fraction = L.downloadFraction(item);
      if (fraction === null) bar.classList.add("unknown");
      fill.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      bar.appendChild(fill);
      texts.appendChild(bar);
    }
    var status = el("span", "row-status", L.downloadStatus(item));
    if (item.state === "failed") status.classList.add("failed");
    texts.appendChild(status);
    node.appendChild(texts);

    var actions = el("span", "row-actions");
    if (item.state === "completed") {
      actions.appendChild(iconButton("file", "downloads.open", function () {
        MB.send({ cmd: "openDownload", id: item.id });
      }));
      actions.appendChild(iconButton("folder", "downloads.showInFolder", function () {
        MB.send({ cmd: "showDownload", id: item.id });
      }));
    }
    if (item.state !== "inProgress") {
      actions.appendChild(iconButton("close", "downloads.remove", function () {
        MB.send({ cmd: "removeDownload", id: item.id });
        items = items.filter(function (d) { return d.id !== item.id; });
        render();
      }));
    }
    node.appendChild(actions);
    if (item.state === "completed") {
      node.addEventListener("dblclick", function () { MB.send({ cmd: "openDownload", id: item.id }); });
    }
    return node;
  }

  function render() {
    list.textContent = "";
    rows = {};
    if (items.length) {
      var card = el("div", "card list-card");
      items.forEach(function (item) {
        var node = row(item);
        rows[item.id] = { item: item, node: node };
        card.appendChild(node);
      });
      list.appendChild(card);
    }
    empty.hidden = !loaded || items.length > 0;
    empty.textContent = MB.t("downloads.empty");
    clearList.hidden = !items.some(function (d) { return d.state !== "inProgress"; });
  }

  // Live progress for this session's downloads.
  function progress(updates) {
    var unknown = false;
    updates.forEach(function (u) {
      var entry = rows[u.id];
      if (!entry) {
        unknown = true;
        return;
      }
      var changedState = entry.item.state !== u.state;
      Object.assign(entry.item, u);
      if (changedState) {
        var fresh = row(entry.item);
        entry.node.replaceWith(fresh);
        entry.node = fresh;
        return;
      }
      var fill = entry.node.querySelector(".progress > span");
      var fraction = L.downloadFraction(entry.item);
      if (fill) fill.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      var status = entry.node.querySelector(".row-status");
      if (status) status.textContent = L.downloadStatus(entry.item);
    });
    if (unknown) request();
    clearList.hidden = !items.some(function (d) { return d.state !== "inProgress"; });
  }

  clearList.addEventListener("click", function () {
    MB.send({ cmd: "clearDownloads" });
  });

  window.mbOnLocaleChange = function () {
    document.title = MB.t("downloads.title");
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
    } else if (msg.type === "downloads") {
      items = Array.isArray(msg.items) ? msg.items : [];
      loaded = true;
      render();
    } else if (msg.type === "progress") {
      if (loaded && Array.isArray(msg.items)) progress(msg.items);
    }
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) request();
  });

  MB.send({ cmd: "getState" });
  request();
})();
