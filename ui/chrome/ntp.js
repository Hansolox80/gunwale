// New Tab page, drawn inside the top bar's web view (which fills the window
// while the active tab shows the New Tab page). Search box, editable Quick
// Links and the Memory Saver badge.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };
  var links = [];
  var editing = false;
  var shown = false;
  var lastInfo = null;
  var lastPrivate = null;

  var ICON_PLUS = '<svg class="icon" viewBox="0 0 16 16"><path d="M8 3.5v9M3.5 8h9"/></svg>';
  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';

  $("wordmark").textContent = MB.meta.appName || "";

  function monoEl(link) {
    var mono = document.createElement("span");
    mono.className = "mono";
    var letter = document.createElement("span");
    letter.className = "mono-letter";
    letter.textContent = MB.monogram(link.title, link.url);
    mono.appendChild(letter);
    mono.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(link.url) || link.title)));
    if (link.favicon) {
      var img = document.createElement("img");
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("load", function () { mono.classList.add("img-ok"); });
      img.addEventListener("error", function () { img.remove(); });
      img.src = link.favicon;
      mono.appendChild(img);
    }
    return mono;
  }

  function renderLinks() {
    var box = $("links");
    box.textContent = "";
    links.forEach(function (link, index) {
      var a = document.createElement("a");
      a.className = "link";
      a.href = link.url;
      a.title = link.url;
      a.draggable = false;
      var name = document.createElement("span");
      name.className = "name";
      name.textContent = link.title;
      a.appendChild(monoEl(link));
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
      }
      // The top bar never navigates itself: links go through Rust.
      a.addEventListener("click", function (e) {
        e.preventDefault();
        if (editing) return;
        MB.send({ cmd: "navigate", input: link.url });
      });
      a.addEventListener("auxclick", function (e) {
        if (e.button !== 1 || editing) return;
        e.preventDefault();
        MB.send({ cmd: "newTab", url: link.url });
      });
      box.appendChild(a);
    });
    if (links.length < 12) {
      var add = document.createElement("button");
      add.type = "button";
      add.className = "link add";
      add.innerHTML = '<span class="mono">' + ICON_PLUS + '</span><span class="name"></span>';
      add.querySelector(".name").textContent = MB.t("newtab.addLink");
      add.addEventListener("click", openForm);
      box.appendChild(add);
    }
    $("edit-links").textContent = MB.t(editing ? "newtab.done" : "newtab.edit");
    $("edit-links").hidden = links.length === 0 && !editing;
  }

  function save() {
    MB.send({
      cmd: "saveQuickLinks",
      links: links.map(function (l) { return { title: l.title, url: l.url }; }),
    });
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
    renderLinks();
  });

  $("link-cancel").addEventListener("click", closeForm);
  $("link-url").addEventListener("input", function () { $("link-url").classList.remove("invalid"); });

  $("edit-links").addEventListener("click", function () {
    editing = !editing;
    renderLinks();
  });

  $("ntp-search").addEventListener("submit", function (e) {
    e.preventDefault();
    var q = $("ntp-query").value.trim();
    if (!q) return;
    $("ntp-query").value = "";
    MB.send({ cmd: "navigate", input: q });
  });

  function renderBadge(info) {
    var badge = $("ntp-badge");
    badge.hidden = !info.showBadge;
    if (!info.showBadge) return;
    var n = info.sleeping;
    $("ntp-badge-text").textContent = n === 0 ? MB.t("newtab.badgeNone") : MB.plural("newtab.badge", n);
  }

  function sameLinks(a, b) {
    if (a.length !== b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i].url !== b[i].url || a[i].title !== b[i].title || a[i].favicon !== b[i].favicon) return false;
    }
    return true;
  }

  window.mbNtp = {
    // `info` is null when the active tab is not the New Tab page.
    render: function (info) {
      var ntp = $("ntp");
      if (!info) {
        if (shown) {
          ntp.hidden = true;
          shown = false;
          editing = false;
          lastInfo = null;
          lastPrivate = null;
          closeForm();
        }
        return;
      }
      lastInfo = info;
      var isPrivate = !!info.isPrivate;
      var modeChanged = !shown || lastPrivate !== isPrivate;
      lastPrivate = isPrivate;

      if (modeChanged) {
        $("links-header").hidden = isPrivate;
        $("links").hidden = isPrivate;
        $("ntp-private").hidden = !isPrivate;
        if (isPrivate) {
          editing = false;
          closeForm();
        }
      }

      if (!isPrivate) {
        var next = Array.isArray(info.quickLinks) ? info.quickLinks.slice() : [];
        if (modeChanged || !sameLinks(next, links)) {
          links = next;
          renderLinks();
        }
      }
      renderBadge(info);
      if (!shown) {
        ntp.hidden = false;
        shown = true;
        $("ntp-query").value = "";
      }
    },
    refreshLocale: function () {
      $("wordmark").textContent = MB.meta.appName || "";
      if (!shown || !lastInfo) return;
      if (!lastInfo.isPrivate) renderLinks();
      renderBadge(lastInfo);
    },
  };
})();
