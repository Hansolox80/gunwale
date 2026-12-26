// Downloads page: this session's downloads (live progress, speed, time left,
// pause/resume/cancel) and earlier ones.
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
  var text = "";
  var rows = {}; // id -> { item, node, and the parts that change with progress }

  function isActive(item) {
    return item.state === "inProgress" || item.state === "paused";
  }

  function matches(item) {
    if (!text) return true;
    var q = text.toLowerCase();
    return (item.fileName || "").toLowerCase().indexOf(q) !== -1 ||
      MB.hostOf(item.url).toLowerCase().indexOf(q) !== -1;
  }

  // Up to three short facts, laid out in columns at the end of the row.
  function facts(item) {
    switch (item.state) {
      case "inProgress":
        return [L.downloadProgress(item), L.formatSpeed(item.speedBps), L.formatEta(item.etaSecs)];
      case "paused":
        return [L.downloadProgress(item), MB.t("downloads.statePaused"), ""];
      case "completed":
        return [L.formatBytes(item.total || item.received), "", ""];
      case "failed":
        return [MB.t("downloads.stateFailed"), "", ""];
      default:
        return [MB.t("downloads.stateCancelled"), "", ""];
    }
  }

  function setText(node, value) {
    if (node.textContent !== value) node.textContent = value;
  }

  // Everything that can change while the state stays the same.
  function patch(entry) {
    var item = entry.item;
    var segments = Number(item.segments) || 0;
    entry.badge.hidden = !isActive(item) || segments < 2;
    setText(entry.badge, MB.t("downloads.acceleratedBadge", { n: segments }));
    facts(item).forEach(function (value, i) {
      setText(entry.facts[i], value);
      entry.facts[i].hidden = !value;
    });
    if (!entry.bar) return;
    var fraction = L.downloadFraction(item);
    entry.bar.classList.toggle("unknown", fraction === null);
    entry.bar.firstChild.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
    entry.openDone.hidden = !item.openWhenDone;
  }

  function sender(cmd, id) {
    return function () { MB.send({ cmd: cmd, id: id }); };
  }

  function actions(item, id) {
    var box = el("span", "row-actions file-actions");
    var add = function (icon, key, cmd) { box.appendChild(L.iconButton(icon, key, sender(cmd, id))); };
    if (item.state === "inProgress" && item.canPause) add("pause", "downloads.pause", "pauseDownload");
    if (item.state === "paused") add("play", "downloads.resume", "resumeDownload");
    if (isActive(item)) {
      add("close", "downloads.cancel", "cancelDownload");
      return box;
    }
    if (item.state === "completed") {
      add("file", "downloads.open", "openDownload");
      add("folder", "downloads.showInFolder", "showDownload");
    } else {
      add("retry", "downloads.retry", "retryDownload");
    }
    box.appendChild(L.removeButton("downloads.remove", function () {
      MB.send({ cmd: "removeDownload", id: id });
      items = items.filter(function (d) { return d.id !== item.id; });
      render();
    }));
    return box;
  }

  function row(item) {
    var id = String(item.id);
    var active = isActive(item);
    var entry = { item: item, bar: null, openDone: null };
    var node = entry.node = el("div", "list-row" + (active ? " is-active" : ""));

    var lead = el("span", "file-icon");
    lead.appendChild(L.icon("file"));
    node.appendChild(lead);

    var texts = el("span", "row-text");
    var titleLine = el("span", "row-line");
    var name = el("span", "row-title", item.fileName || "");
    name.title = item.fileName || "";
    titleLine.appendChild(name);
    entry.badge = el("span", "seg-badge");
    titleLine.appendChild(entry.badge);
    texts.appendChild(titleLine);

    if (active) {
      var toggle = sender("toggleOpenWhenDone", id);
      name.title = MB.t("downloads.openWhenDoneHint");
      name.addEventListener("dblclick", toggle);
      entry.openDone = L.button("open-when-done", MB.t("downloads.openWhenDone"), toggle);
      entry.openDone.title = MB.t("downloads.openWhenDoneHint");
      titleLine.appendChild(entry.openDone);
      entry.bar = el("span", "progress" + (item.state === "paused" ? " paused" : ""));
      entry.bar.appendChild(el("span"));
      texts.appendChild(entry.bar);
    } else if (item.state === "completed") {
      node.addEventListener("dblclick", function (e) {
        if (!e.target.closest("button, a")) MB.send({ cmd: "openDownload", id: id });
      });
    }

    var detail = el("span", "row-line");
    var href = L.safeHref(item.url);
    var source = el(href ? "a" : "span", "row-detail", MB.hostOf(item.url) || item.url || "");
    if (href) {
      source.href = href;
      source.title = item.url;
    }
    detail.appendChild(source);
    entry.facts = [0, 1, 2].map(function (i) {
      var fact = el("span", "row-fact" + (i === 0 && item.state === "failed" ? " failed" : ""));
      detail.appendChild(fact);
      return fact;
    });
    texts.appendChild(detail);
    var reason = item.state === "failed" && typeof item.error === "string" ? item.error.trim() : "";
    if (reason) texts.appendChild(el("span", "row-error", reason));
    node.appendChild(texts);
    node.appendChild(actions(item, id));
    patch(entry);
    return entry;
  }

  function updateClear() {
    clearList.hidden = !items.some(function (d) { return !isActive(d); });
  }

  function render() {
    list.textContent = "";
    rows = {};
    var visible = items.filter(matches);
    if (visible.length) {
      var card = el("div", "card list-card");
      visible.forEach(function (item) {
        var entry = rows[item.id] = row(item);
        card.appendChild(entry.node);
      });
      list.appendChild(card);
    }
    empty.hidden = !loaded || visible.length > 0;
    empty.textContent = MB.t(text ? "downloads.noResults" : "downloads.empty");
    updateClear();
  }

  // Live progress: patch the rows in place, rebuild one only when its state changes.
  function progress(updates) {
    var unknown = false;
    updates.forEach(function (u) {
      var item = items.find(function (d) { return d.id === u.id; });
      if (!item) {
        unknown = true;
        return;
      }
      var changed = item.state !== u.state;
      Object.assign(item, u);
      var entry = rows[u.id];
      if (!entry) return;
      if (changed) {
        rows[u.id] = row(item);
        entry.node.replaceWith(rows[u.id].node);
      } else {
        patch(entry);
      }
    });
    if (unknown) request();
    updateClear();
  }

  function request() {
    MB.send({ cmd: "getDownloads" });
  }

  L.initPage("downloads", render, function (msg) {
    if (msg.type === "downloads") {
      items = Array.isArray(msg.items) ? msg.items : [];
      loaded = true;
      render();
    } else if (msg.type === "progress" && loaded && Array.isArray(msg.items)) {
      progress(msg.items);
    }
  });

  L.bindSearch($("query"), function (value) {
    text = value;
    render();
  });
  clearList.addEventListener("click", function () { MB.send({ cmd: "clearDownloads" }); });

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) request();
  });

  MB.send({ cmd: "getState" });
  request();
})();
