// Downloads page: this session's downloads (live progress, speed, ETA, pause/resume/cancel) and earlier ones.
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
    pause: '<svg class="icon" viewBox="0 0 16 16"><path d="M5.5 3.5v9M10.5 3.5v9"/></svg>',
    play: '<svg class="icon" viewBox="0 0 16 16"><path d="M5.2 3.6 12.2 8 5.2 12.4Z"/></svg>',
    retry: '<svg class="icon" viewBox="0 0 16 16"><path d="M13 8a5 5 0 1 1-1.6-3.7"/><path d="M12.2 2v2.9H9.3"/></svg>',
    close: '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7M11.5 4.5l-7 7"/></svg>',
  };

  function isActiveState(state) {
    return state === "inProgress" || state === "paused";
  }

  function round1(n) {
    return n >= 100 ? Math.round(n).toString() : (Math.round(n * 10) / 10).toString();
  }

  function formatSpeed(bps) {
    var n = Number(bps) || 0;
    if (n <= 0) return "";
    if (n < 1024) return MB.t("downloads.speedBps", { n: Math.round(n) });
    if (n < 1024 * 1024) return MB.t("downloads.speedKbps", { n: round1(n / 1024) });
    return MB.t("downloads.speedMbps", { n: round1(n / (1024 * 1024)) });
  }

  function formatEta(secs) {
    var n = Number(secs);
    if (!isFinite(n) || n <= 0) return "";
    if (n < 60) return MB.t("downloads.etaSeconds", { n: Math.max(1, Math.round(n)) });
    return MB.t("downloads.etaMinutes", { n: Math.max(1, Math.ceil(n / 60)) });
  }

  function formatProgress(item) {
    return item.total
      ? MB.t("downloads.progress", { received: L.formatBytes(item.received), total: L.formatBytes(item.total) })
      : MB.t("downloads.progressUnknown", { received: L.formatBytes(item.received) });
  }

  function richStatus(item) {
    if (item.state === "inProgress") {
      var parts = [];
      var speed = formatSpeed(item.speedBps);
      var eta = formatEta(item.etaSecs);
      if (!speed && !eta) parts.push(MB.t("downloads.stateInProgress"));
      parts.push(formatProgress(item));
      if (speed) parts.push(speed);
      if (eta) parts.push(eta);
      return parts.join(" · ");
    }
    if (item.state === "paused") {
      return MB.t("downloads.statePaused") + " · " + formatProgress(item);
    }
    if (item.state === "failed" && typeof item.error === "string" && item.error.trim()) {
      return MB.t("downloads.failedReason", { reason: item.error.trim() });
    }
    return L.downloadStatus(item);
  }

  function updateAccelBadge(badge, item) {
    if (!badge) return;
    var segs = Number(item.segments) || 0;
    var show = isActiveState(item.state) && segs > 1;
    badge.hidden = !show;
    if (show) {
      var text = MB.t("downloads.acceleratedBadge", { n: segs });
      if (badge.textContent !== text) badge.textContent = text;
    }
  }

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
    var active = isActiveState(item.state);
    var node = el("div", "list-row download" + (active ? " is-active" : "") + (item.state === "paused" ? " is-paused" : ""));
    var lead = el("span", "file-icon");
    lead.innerHTML = ICONS.file;
    node.appendChild(lead);

    var texts = el("span", "row-text");
    var titleLine = el("span", "row-title-line");
    var name = el("span", "row-title", item.fileName || "");
    titleLine.appendChild(name);
    var badge = el("span", "dl-accel-badge");
    updateAccelBadge(badge, item);
    titleLine.appendChild(badge);
    if (active) {
      name.title = MB.t("downloads.openWhenDoneHint");
      name.style.cursor = "pointer";
      name.addEventListener("dblclick", function (e) {
        e.stopPropagation();
        MB.send({ cmd: "toggleOpenWhenDone", id: String(item.id) });
      });
      var openDone = el("button", "dl-accel-badge dl-open-when-done", MB.t("downloads.openWhenDone"));
      openDone.type = "button";
      openDone.hidden = !item.openWhenDone;
      openDone.title = MB.t("downloads.openWhenDoneHint");
      openDone.style.cursor = "pointer";
      openDone.addEventListener("click", function (e) {
        e.stopPropagation();
        MB.send({ cmd: "toggleOpenWhenDone", id: String(item.id) });
      });
      titleLine.appendChild(openDone);
    }
    texts.appendChild(titleLine);

    var href = L.safeHref(item.url);
    var source = el(href ? "a" : "span", "row-detail", MB.hostOf(item.url) || item.url || "");
    if (href) {
      source.href = href;
      source.title = item.url;
    }
    texts.appendChild(source);

    if (active) {
      var bar = el("span", "progress" + (item.state === "paused" ? " paused" : ""));
      var fill = el("span");
      var fraction = L.downloadFraction(item);
      if (fraction === null) bar.classList.add("unknown");
      fill.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      bar.appendChild(fill);
      texts.appendChild(bar);
    }

    var status = el("span", "row-status", richStatus(item));
    if (item.state === "failed") status.classList.add("failed");
    texts.appendChild(status);
    node.appendChild(texts);

    var actions = el("span", "row-actions");
    if (item.state === "inProgress") {
      actions.appendChild(iconButton("pause", "downloads.pause", function () {
        MB.send({ cmd: "pauseDownload", id: String(item.id) });
      }));
      actions.appendChild(iconButton("close", "downloads.cancel", function () {
        MB.send({ cmd: "cancelDownload", id: String(item.id) });
      }));
    } else if (item.state === "paused") {
      actions.appendChild(iconButton("play", "downloads.resume", function () {
        MB.send({ cmd: "resumeDownload", id: String(item.id) });
      }));
      actions.appendChild(iconButton("close", "downloads.cancel", function () {
        MB.send({ cmd: "cancelDownload", id: String(item.id) });
      }));
    } else if (item.state === "completed") {
      actions.appendChild(iconButton("file", "downloads.open", function () {
        MB.send({ cmd: "openDownload", id: String(item.id) });
      }));
      actions.appendChild(iconButton("folder", "downloads.showInFolder", function () {
        MB.send({ cmd: "showDownload", id: String(item.id) });
      }));
    } else if (item.state === "cancelled" || item.state === "failed") {
      actions.appendChild(iconButton("retry", "downloads.retry", function () {
        MB.send({ cmd: "retryDownload", id: String(item.id) });
      }));
    }
    if (!active) {
      actions.appendChild(iconButton("close", "downloads.remove", function () {
        MB.send({ cmd: "removeDownload", id: String(item.id) });
        items = items.filter(function (d) { return d.id !== item.id; });
        render();
      }));
    }
    node.appendChild(actions);
    if (item.state === "completed") {
      node.addEventListener("dblclick", function () { MB.send({ cmd: "openDownload", id: String(item.id) }); });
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
    clearList.hidden = !items.some(function (d) { return !isActiveState(d.state); });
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
      var bar = entry.node.querySelector(".progress");
      var fill = entry.node.querySelector(".progress > span");
      var fraction = L.downloadFraction(entry.item);
      if (bar) bar.classList.toggle("unknown", fraction === null);
      if (fill) fill.style.transform = "scaleX(" + (fraction === null ? 1 : fraction) + ")";
      var status = entry.node.querySelector(".row-status");
      if (status) {
        status.textContent = richStatus(entry.item);
        status.classList.toggle("failed", entry.item.state === "failed");
      }
      var badge = entry.node.querySelector(".dl-accel-badge:not(.dl-open-when-done)");
      updateAccelBadge(badge, entry.item);
      var openDone = entry.node.querySelector(".dl-open-when-done");
      if (openDone) openDone.hidden = !entry.item.openWhenDone;
    });
    if (unknown) request();
    clearList.hidden = !items.some(function (d) { return !isActiveState(d.state); });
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
