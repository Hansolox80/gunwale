// New Tab page: search box, editable Quick Links and the Memory Saver badge.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };
  var links = [];
  var editing = false;

  var ICON_PLUS = '<svg class="icon" viewBox="0 0 16 16"><path d="M8 3.5v9M3.5 8h9"/></svg>';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';

  document.title = MB.t("newtab.title");
  $("wordmark").textContent = MB.meta.appName || "";
  MB.applyI18n();

  function renderLinks() {
    var box = $("links");
    box.textContent = "";
    links.forEach(function (link, index) {
      var a = document.createElement("a");
      a.className = "link";
      a.href = link.url;
      a.title = link.url;
      var mono = document.createElement("span");
      mono.className = "mono";
      mono.textContent = MB.monogram(link.title, link.url);
      mono.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(link.url) || link.title)));
      var name = document.createElement("span");
      name.className = "name";
      name.textContent = link.title;
      a.appendChild(mono);
      a.appendChild(name);
      if (editing) {
        var remove = document.createElement("button");
        remove.className = "remove";
        remove.type = "button";
        remove.innerHTML = ICON_CLOSE;
        remove.title = MB.t("newtab.remove");
        remove.setAttribute("aria-label", MB.t("newtab.remove"));
        remove.addEventListener("click", function (e) {
          e.preventDefault();
          e.stopPropagation();
          links.splice(index, 1);
          save();
          renderLinks();
        });
        a.appendChild(remove);
        a.addEventListener("click", function (e) { e.preventDefault(); });
      }
      box.appendChild(a);
    });
    if (links.length < 12) {
      var add = document.createElement("button");
      add.type = "button";
      add.className = "link add";
      add.innerHTML = '<span class="mono">' + ICON_PLUS + '</span><span class="name"></span>';
      add.querySelector(".name").textContent = MB.t("newtab.addLink");
      add.style.background = "transparent";
      add.addEventListener("click", openForm);
      box.appendChild(add);
    }
    $("edit-links").textContent = MB.t(editing ? "newtab.done" : "newtab.edit");
    $("edit-links").hidden = links.length === 0 && !editing;
  }

  function save() {
    MB.send({ cmd: "saveQuickLinks", links: links });
  }

  function openForm() {
    $("link-form").hidden = false;
    $("link-title").value = "";
    $("link-url").value = "";
    $("link-url").classList.remove("invalid");
    $("link-title").focus();
  }

  function closeForm() {
    $("link-form").hidden = true;
  }

  // Loose client-side check; Rust normalises and validates again.
  function looksLikeUrl(text) {
    return /^(https?:\/\/)?[^\s/?#]+\.[^\s/?#]{2,}([/?#]\S*)?$/i.test(text) || /^(https?:\/\/)?localhost(:\d+)?/i.test(text);
  }

  $("link-form").addEventListener("submit", function (e) {
    e.preventDefault();
    var url = $("link-url").value.trim();
    if (!looksLikeUrl(url)) {
      $("link-url").classList.add("invalid");
      $("link-url").title = MB.t("newtab.invalidUrl");
      $("link-url").focus();
      return;
    }
    links.push({ title: $("link-title").value.trim(), url: url });
    save();
    closeForm();
  });

  $("link-cancel").addEventListener("click", closeForm);
  $("link-url").addEventListener("input", function () { $("link-url").classList.remove("invalid"); });

  $("edit-links").addEventListener("click", function () {
    editing = !editing;
    renderLinks();
  });

  $("search").addEventListener("submit", function (e) {
    e.preventDefault();
    var q = $("query").value.trim();
    if (q) MB.send({ cmd: "navigate", input: q });
  });

  function renderBadge(state) {
    var badge = $("badge");
    badge.hidden = !state.showBadge;
    if (!state.showBadge) return;
    var n = state.stats.sleeping;
    $("badge-text").textContent = n === 0 ? MB.t("newtab.badgeNone") : MB.plural("newtab.badge", n);
  }

  window.mbReceive = function (msg) {
    if (!msg || msg.type !== "state") return;
    MB.applyAppearance(msg.appearance);
    links = Array.isArray(msg.quickLinks) ? msg.quickLinks.slice() : [];
    renderLinks();
    renderBadge(msg);
  };

  // Refresh the badge when the user comes back to this tab.
  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  renderLinks();
  MB.send({ cmd: "getState" });
})();
