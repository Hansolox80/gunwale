// The Time Machine: saved pages on a line of time, and saved sessions. Rust has the data
// (src/timemachine) and answers each question by its number.
// Titles, addresses and texts come from websites: always textContent, never HTML.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var C = window.MBCompare;
  var el = L.el;
  var pages = (MB.meta && MB.meta.pages) || {};

  function $(id) { return document.getElementById(id); }
  function t(key, vars) { return MB.t("timeMachine." + key, vars); }
  function many(key, n) { return MB.plural("timeMachine." + key, n); }

  // ---------- Questions and answers ----------

  var asked = 0;
  var waiting = {};

  function ask(what, args, done) {
    var question = Object.assign({ what: what }, args || {});
    asked += 1;
    if (done) waiting[asked] = done;
    MB.send({ cmd: "timeMachine", n: asked, ask: question });
  }

  var toastTimer;
  function toast(text) {
    $("toast").textContent = text;
    $("toast").classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { $("toast").classList.remove("show"); }, 3200);
  }

  function tellSaved(answer) {
    toast(answer ? t("savedFile", { name: answer.name }) : t("failed"));
  }
  function tellCopied(answer) {
    toast(t(answer ? "copied" : "failed"));
  }
  function copy(text) { ask("copy", { text: text }, tellCopied); }
  function open(url) { ask("open", { url: url }); }

  // ---------- What the page shows ----------

  var S = {
    view: "pages",
    prefs: { mode: "smart", watched: [], never: [] },
    isPrivate: false,
    domains: null,
    usage: null,
    domain: null,
    page: null, // null: every page of the site
    pages: [],
    snapshots: [], // oldest first
    id: null,
    before: null, // the one to compare with, when the person chose it
    tab: "compare",
    shows: "text",
    query: "",
    icons: {},
  };

  function shown() {
    return S.snapshots.find(function (s) { return s.id === S.id; }) || null;
  }
  function samePage(snapshot) {
    return S.snapshots.filter(function (s) { return s.page === snapshot.page; }).reverse();
  }

  function short(hash) { return "#" + hash.slice(0, 6); }
  function locale() { return (MB.meta && MB.meta.language) || "en"; }
  function day(seconds) {
    var today = L.dayKey(Date.now() / 1000), that = L.dayKey(seconds);
    if (that >= today - 90000000) return L.dayLabel(seconds);
    var date = new Date(seconds * 1000);
    var opts = { day: "numeric", month: "short" };
    if (date.getFullYear() !== new Date().getFullYear()) opts.year = "numeric";
    return date.toLocaleDateString(locale(), opts);
  }
  function when(seconds) { return day(seconds) + " " + L.timeLabel(seconds); }
  function label(s) { return when(s.takenAt) + "  " + short(s.hash) + (s.note ? "  " + s.note : ""); }
  function pathOf(url) {
    try {
      var u = new URL(url);
      return decodeURI(u.pathname + u.search);
    } catch (_) { return url; }
  }

  // "+14 −3", or what else changed.
  function delta(d) {
    var box = el("span", "tm-delta tm-mono");
    if (!d) {
      box.textContent = t("first");
      return box;
    }
    if (d.added) box.appendChild(el("span", "plus", "+" + d.added));
    if (d.removed) box.appendChild(el("span", "minus", "−" + d.removed));
    if (!box.firstChild) {
      var links = d.linksAdded + d.linksRemoved, images = d.imagesAdded + d.imagesRemoved;
      if (links) box.textContent = many("links", links);
      else if (images) box.textContent = many("images", images);
      else box.textContent = t("onlyLooks");
    }
    return box;
  }
  function changed(s) {
    var d = s.delta;
    return !d || d.added + d.removed + d.linksAdded + d.linksRemoved + d.imagesAdded + d.imagesRemoved > 0;
  }

  function originOf(url) {
    try { return new URL(url).origin; } catch (_) { return ""; }
  }
  function site(url, title) {
    var box = L.siteIcon(url, title, S.icons[originOf(url)]);
    box.dataset.origin = originOf(url);
    return box;
  }
  function askIcons(urls) {
    var wanted = urls.map(originOf).filter(function (o, i, all) {
      return o && !(o in S.icons) && all.indexOf(o) === i;
    });
    wanted.forEach(function (o) { S.icons[o] = ""; });
    if (wanted.length) ask("icons", { origins: wanted });
  }
  function takeIcons(icons) {
    Object.assign(S.icons, icons);
    document.querySelectorAll(".site-icon[data-origin]").forEach(function (box) {
      var icon = icons[box.dataset.origin];
      if (icon) box.replaceWith(site(box.dataset.origin, ""));
    });
  }

  // A button with a picture and, when there is room, its name.
  function action(icon, key, run, named) {
    var b = L.button(named ? "btn ghost" : "row-action", null, MB.single(run));
    b.appendChild(L.icon(icon));
    if (named) b.appendChild(el("span", null, t(key)));
    else {
      b.title = t(key);
      b.setAttribute("aria-label", b.title);
    }
    return b;
  }

  function closeModal() {
    var open = document.querySelector(".modal-backdrop");
    if (open) open.remove();
  }
  // `fill(modal, close)` puts the content in and returns what gets the focus.
  function modal(title, fill) {
    var last = document.activeElement;
    closeModal();
    var back = el("div", "modal-backdrop");
    var box = el("div", "modal");
    box.setAttribute("role", "dialog");
    box.setAttribute("aria-modal", "true");
    var head = el("h2", null, title);
    head.id = "modal-title";
    box.setAttribute("aria-labelledby", head.id);
    box.appendChild(head);
    function close() {
      back.remove();
      if (last && last.isConnected) last.focus();
    }
    var first = fill(box, close);
    back.appendChild(box);
    back.addEventListener("mousedown", function (e) { if (e.target === back) close(); });
    back.addEventListener("keydown", function (e) {
      if (e.key === "Escape") { e.stopPropagation(); close(); }
      if (e.key !== "Tab") return;
      var all = box.querySelectorAll("button, input, textarea, a[href]");
      var end = e.shiftKey ? all[0] : all[all.length - 1];
      if (document.activeElement !== end) return;
      e.preventDefault();
      (e.shiftKey ? all[all.length - 1] : all[0]).focus();
    });
    document.body.appendChild(back);
    if (first) first.focus();
  }
  function confirm(title, text, yes, run) {
    modal(title, function (box, close) {
      box.appendChild(el("p", "modal-desc", text));
      var row = el("div", "modal-actions");
      var no = L.button("btn", t("cancel"), close);
      row.append(no, L.button("btn danger", yes, function () { close(); run(); }));
      box.appendChild(row);
      return no;
    });
  }
  function askText(title, value, hint, limit, run) {
    modal(title, function (box, close) {
      var form = el("form");
      var input = el("input", "field");
      input.type = "text";
      input.value = value;
      input.maxLength = limit;
      input.placeholder = hint;
      input.setAttribute("aria-label", title);
      var row = el("div", "modal-actions");
      var save = el("button", "btn primary", t("save"));
      save.type = "submit";
      row.append(L.button("btn", t("cancel"), close), save);
      form.append(input, row);
      form.addEventListener("submit", function (e) {
        e.preventDefault();
        close();
        run(input.value.trim());
      });
      box.appendChild(form);
      return input;
    });
  }

  // ---------- The bar at the top ----------

  function showUsage() {
    var u = S.usage;
    $("usage").hidden = !u;
    if (!u) return;
    var limit = S.prefs.limitMb * 1024 * 1024;
    $("usage-text").textContent = L.formatBytes(u.used) + " / " + L.formatBytes(limit);
    $("usage-bar").style.transform = "scaleX(" + Math.min(1, u.used / limit) + ")";
    $("usage").title = many("snapshots", u.snapshots) + " · " + many("sessionCount", u.sessions) +
      (u.alone > u.used ? "\n" + t("saved", { size: L.formatBytes(u.alone - u.used) }) : "");
  }

  function showBar() {
    document.querySelectorAll('input[name="view"]').forEach(function (i) { i.checked = i.value === S.view; });
    document.querySelectorAll('input[name="mode"]').forEach(function (i) { i.checked = i.value === S.prefs.mode; });
    ["views", "find", "modes", "to-settings"].forEach(function (id) { $(id).hidden = S.isPrivate; });
    showUsage();
  }

  function showView() {
    var isEmpty = S.isPrivate || (S.view === "pages" && !S.query && S.domains && !S.domains.length);
    $("empty").hidden = !isEmpty;
    $("empty").textContent = t(S.isPrivate ? "private" : S.prefs.mode === "manual" ? "emptyManual" : "empty");
    $("results").hidden = isEmpty || !S.query;
    $("pages-view").hidden = isEmpty || Boolean(S.query) || S.view !== "pages" || !S.domains;
    $("sessions-view").hidden = isEmpty || Boolean(S.query) || S.view !== "sessions";
  }

  function load() {
    if (S.isPrivate) return;
    ask("state", {}, function (data) {
      if (!data) return;
      S.usage = data.usage;
      S.domains = data.domains;
      showUsage();
      if (S.domain && !S.domains.some(function (d) { return d.name === S.domain; })) S.domain = null;
      if (!S.domain && S.domains.length) choose(S.domains[0].name, null, null);
      else {
        if (S.domain) loadLine();
        showDomains();
      }
      showView();
      askIcons(S.domains.map(function (d) { return d.url; }));
    });
    if (S.view === "sessions") loadSessions();
  }

  // ---------- Sites and their pages ----------

  function choose(domain, page, id, tab) {
    S.domain = domain;
    S.page = page;
    S.id = id;
    S.before = null;
    if (tab) S.tab = tab;
    $("stage").textContent = "";
    showDomains();
    loadLine();
  }

  function loadLine() {
    var domain = S.domain, page = S.page;
    ask("timeline", { domain: domain, page: page }, function (data) {
      if (!data || S.domain !== domain || S.page !== page) return;
      var before = JSON.stringify(shown());
      S.pages = data.pages;
      S.snapshots = data.snapshots;
      if (page !== null && !S.snapshots.length) return choose(domain, null, null);
      var kept = shown();
      if (!kept) {
        var last = S.snapshots[S.snapshots.length - 1];
        S.id = last ? last.id : null;
      }
      showDomains();
      showHead();
      showLine();
      // What is on the screen stays when nothing about it changed.
      if (!kept || JSON.stringify(kept) !== before || !$("stage").firstChild) showSnapshot();
    });
  }

  function isWatched(domain) { return S.prefs.watched.indexOf(domain) !== -1; }
  function isNever(domain) { return S.prefs.never.indexOf(domain) !== -1; }

  function showDomains() {
    var box = $("domains");
    var filter = $("filter").value.trim().toLowerCase();
    var focus = document.activeElement && box.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    var top = box.scrollTop;
    box.textContent = "";
    var found = (S.domains || []).filter(function (d) { return d.name.toLowerCase().indexOf(filter) !== -1; });
    // The watched ones first, each half by the last change.
    found.sort(function (a, b) { return isWatched(b.name) - isWatched(a.name) || b.lastAt - a.lastAt; });
    found.forEach(function (d) {
      var here = d.name === S.domain;
      var row = el("div", "folder-row tm-domain" + (here ? " active" : ""));
      var b = L.button("folder-btn", null, function () { if (!here || S.page !== null) choose(d.name, null, null); });
      b.dataset.key = d.name;
      if (here) b.setAttribute("aria-current", "true");
      var text = el("span", "folder-label");
      text.append(el("span", null, d.name), el("span", "tm-when", day(d.lastAt)));
      b.append(site(d.url, d.name), text, el("span", "folder-count tm-mono", d.snapshots));
      b.title = many("snapshots", d.snapshots) + " · " + many("pageCount", d.pages);
      row.append(b, star(d.name));
      box.appendChild(row);
      if (here && S.pages.length > 1) {
        box.appendChild(pageRow(null, t("allPages"), d.snapshots, ""));
        S.pages.forEach(function (p) { box.appendChild(pageRow(p.id, p.title || pathOf(p.url), p.snapshots, p.url)); });
      }
    });
    if (!found.length) box.appendChild(el("p", "tm-nothing", t("noSites")));
    box.scrollTop = top;
    if (focus) {
      var again = box.querySelector('[data-key="' + CSS.escape(focus) + '"]');
      if (again) again.focus();
    }
  }

  function pageRow(id, title, count, url) {
    var here = S.page === id;
    var row = el("div", "folder-row tm-page" + (here ? " chosen" : ""));
    var b = L.button("folder-btn", null, function () { choose(S.domain, id, null); });
    b.dataset.key = "page " + id;
    if (here) b.setAttribute("aria-current", "true");
    b.title = url;
    b.append(el("span", "folder-label", title), el("span", "folder-count tm-mono", count));
    row.appendChild(b);
    return row;
  }

  function star(domain) {
    var on = isWatched(domain);
    var b = action("star", on ? "unwatch" : "watch", function () { ask("watch", { domain: domain, on: !on }); });
    b.classList.add("tm-star");
    b.dataset.key = "star " + domain;
    b.classList.toggle("on", on);
    b.setAttribute("aria-pressed", String(on));
    return b;
  }

  function showHead() {
    var box = $("domain-head");
    box.textContent = "";
    var d = (S.domains || []).find(function (d) { return d.name === S.domain; });
    if (!d) return;
    var text = el("div", "row-text");
    text.append(el("h2", null, d.name), el("p", "row-detail", many("snapshots", d.snapshots) + " · " + many("pageCount", d.pages)));
    var buttons = el("div", "tm-buttons");
    var watched = isWatched(d.name), never = isNever(d.name);
    var watch = action("star", watched ? "unwatch" : "watch", function () { ask("watch", { domain: d.name, on: !watched }); }, true);
    watch.classList.toggle("on", watched);
    watch.title = t("watchNote");
    var off = action("block", never ? "saveAgain" : "never", function () { ask("never", { domain: d.name, on: !never }); }, true);
    off.title = t("neverNote");
    var gone = action("trash", S.page === null ? "deleteSite" : "deletePage", function () {
      var one = S.page;
      var page = S.pages.find(function (p) { return p.id === one; });
      var name = page ? page.title || page.url : d.name;
      confirm(t("deleteTitle"), many("deleteAll", page ? page.snapshots : d.snapshots) + "\n" + name, t("delete"), function () {
        if (one === null) ask("deleteDomain", { domain: d.name }, removed);
        else ask("deletePage", { id: one }, removed);
      });
    }, true);
    buttons.append(watch, off, gone);
    box.append(site(d.url, d.name), text, buttons);
  }

  function removed(answer) {
    toast(t(answer ? "deleted" : "failed"));
    load();
  }

  // ---------- The line of time ----------

  function showLine() {
    var box = $("line");
    box.textContent = "";
    box.setAttribute("aria-label", t("line"));
    var key = null, group = null;
    S.snapshots.forEach(function (s) {
      if (L.dayKey(s.takenAt) !== key) {
        key = L.dayKey(s.takenAt);
        group = el("div", "tm-day");
        group.append(el("span", "tm-day-name", day(s.takenAt)), el("div", "tm-nodes"));
        box.appendChild(group);
      }
      group.lastChild.appendChild(node(s));
    });
    mark(false);
  }

  function node(s) {
    var b = L.button("tm-node" + (changed(s) ? " changed" : ""), null, function () { select(s.id); });
    b.dataset.id = s.id;
    b.title = (s.title ? s.title + "\n" : "") + s.url + (s.note ? "\n" + s.note : "");
    var dot = el("span", "tm-dot");
    if (s.pinned) dot.appendChild(L.icon("pin"));
    var time = el("span", "tm-time tm-mono", L.timeLabel(s.takenAt) + " ");
    time.appendChild(el("span", "tm-hash", short(s.hash)));
    b.append(dot, time, delta(s.delta));
    if (s.note) b.appendChild(el("span", "tm-tag", s.note));
    else if (S.page === null && S.pages.length > 1) b.appendChild(el("span", "tm-hash", pathOf(s.url)));
    return b;
  }

  // Which node is chosen, without drawing the line again.
  function mark(focus) {
    $("line").querySelectorAll(".tm-node").forEach(function (b) {
      var here = Number(b.dataset.id) === S.id;
      b.classList.toggle("chosen", here);
      b.tabIndex = here ? 0 : -1;
      b.setAttribute("aria-pressed", String(here));
      if (!here) return;
      if (focus) b.focus({ preventScroll: true });
      b.scrollIntoView({ block: "nearest", inline: "center" });
    });
  }

  function select(id, tab) {
    if (id === S.id && !tab) return;
    S.id = id;
    S.before = null;
    if (tab) S.tab = tab;
    mark($("line").contains(document.activeElement));
    showSnapshot();
  }

  function step(by) {
    var at = S.snapshots.findIndex(function (s) { return s.id === S.id; });
    var next = S.snapshots[at + by];
    if (next) select(next.id);
  }

  document.addEventListener("keydown", function (e) {
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey || $("pages-view").hidden) return;
    if (/^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) || document.querySelector(".modal-backdrop")) return;
    if (e.target.closest('[role="tablist"]')) return;
    var by = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (!by) return;
    e.preventDefault();
    step(by);
  });

  $("line").addEventListener("wheel", function (e) {
    var box = $("line");
    if (!e.deltaY || e.deltaX || e.ctrlKey || box.scrollWidth <= box.clientWidth) return;
    e.preventDefault();
    box.scrollLeft += e.deltaMode ? e.deltaY * 32 : e.deltaY;
  }, { passive: false });

  // ---------- One snapshot ----------

  function tabsOf(s) { return ["compare", "preview"].concat(s.live ? "scripts" : [], "recover", "details"); }

  function showSnapshot() {
    var s = shown();
    $("snap").textContent = $("tabs").textContent = $("stage").textContent = "";
    if (!s) return;
    var text = el("div", "row-text");
    var title = el("h3", "row-title", s.title || s.url);
    var about = el("p", "row-detail");
    var link = el("a", "tm-mono", s.url);
    link.href = s.url;
    link.title = t("openOriginal");
    link.addEventListener("click", function (e) { e.preventDefault(); open(s.url); });
    about.append(el("span", null, when(s.takenAt)), " · ", el("span", "tm-mono", short(s.hash)), " · ", link);
    text.append(title, about);

    var buttons = el("div", "tm-buttons");
    var pin = action("pin", s.pinned ? "unpin" : "pin", function () { ask("pin", { id: s.id, on: !s.pinned }, orFailed); });
    pin.classList.toggle("on", s.pinned);
    pin.setAttribute("aria-pressed", String(s.pinned));
    buttons.append(
      pin,
      action("edit", s.note ? "editNote" : "addNote", function () {
        askText(t("note"), s.note, t("noteHint"), 500, function (note) { ask("note", { id: s.id, text: note }, orFailed); });
      }),
      action("compare", "compareWith", function () {
        S.tab = "compare";
        showSnapshot();
        var pick = $("stage").querySelector("select, .btn");
        if (pick) pick.focus();
      }),
      action("external", "openOriginal", function () { open(s.url); }),
      exporter(s),
      action("trash", "delete", function () {
        confirm(t("deleteTitle"), label(s), t("delete"), function () { ask("delete", { id: s.id }, removed); });
      })
    );
    $("snap").append(text, buttons);

    var names = tabsOf(s);
    if (names.indexOf(S.tab) === -1) S.tab = "preview";
    names.forEach(function (name) {
      var b = L.button("tm-tab", t("tabs." + name), function () { S.tab = name; showTab(s); });
      b.setAttribute("role", "tab");
      b.dataset.tab = name;
      $("tabs").appendChild(b);
    });
    showTab(s);
  }

  function orFailed(answer) { if (!answer) toast(t("failed")); }

  $("tabs").addEventListener("keydown", function (e) {
    var by = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (!by) return;
    e.preventDefault();
    var names = tabsOf(shown());
    var next = names[(names.indexOf(S.tab) + by + names.length) % names.length];
    $("tabs").querySelector('[data-tab="' + next + '"]').click();
    $("tabs").querySelector('[data-tab="' + next + '"]').focus();
  });

  // The kinds of file under one button.
  function exporter(s) {
    var box = el("details", "tm-menu");
    var head = el("summary", "row-action");
    head.appendChild(L.icon("export"));
    head.title = t("export");
    head.setAttribute("aria-label", head.title);
    var list = el("div", "tm-menu-list");
    [["html", "exportHtml"], ["markdown", "exportMarkdown"], ["text", "exportText"]].forEach(function (kind) {
      list.appendChild(L.button("tm-menu-item", t(kind[1]), function () {
        box.open = false;
        ask("export", { id: s.id, as: kind[0] }, tellSaved);
      }));
    });
    box.append(head, list);
    box.addEventListener("keydown", function (e) {
      if (e.key === "Escape" && box.open) { e.stopPropagation(); box.open = false; head.focus(); }
    });
    return box;
  }
  document.addEventListener("click", function (e) {
    document.querySelectorAll("details.tm-menu[open]").forEach(function (m) { if (!m.contains(e.target)) m.open = false; });
  });

  // Goes up with each tab that is shown: the stage stays the same element.
  var turn = 0;

  function showTab(s) {
    var stage = $("stage");
    turn++;
    stage.textContent = "";
    stage.className = "tm-stage " + S.tab;
    $("tabs").querySelectorAll(".tm-tab").forEach(function (b) {
      var here = b.dataset.tab === S.tab;
      b.setAttribute("aria-selected", String(here));
      b.tabIndex = here ? 0 : -1;
    });
    ({ compare: showCompare, preview: showPreview, scripts: showScripts, recover: showRecover, details: showDetails })[S.tab](stage, s);
  }

  // Ask for something of this snapshot. An answer that comes after another one was chosen is dropped.
  function askOf(s, what, stage, done) {
    var mine = turn;
    ask(what, { id: s.id }, function (data) {
      if (S.id !== s.id || mine !== turn || !stage.isConnected) return;
      if (data) done(data);
      else stage.appendChild(el("p", "list-empty", MB.t("pages.readFailed")));
    });
  }

  // Save the page as it is now and compare it with this snapshot.
  function compareNow(id, button) {
    var name = button.textContent;
    button.disabled = true;
    button.textContent = t("comparing");
    ask("compareNow", { id: id }, function (data) {
      button.disabled = false;
      button.textContent = name;
      if (!data) return toast(t("compareFailed"));
      if (data.why) return toast(MB.t("machine." + data.why));
      if (data.same && data.id === id) return toast(t("stillSame"));
      goTo(data.id, "compare", id);
    });
  }

  var tools = {
    ask: ask,
    open: open,
    label: label,
    now: compareNow,
    pick: function (a, b) {
      S.before = a;
      if (b !== S.id) {
        S.id = b;
        mark(false);
        showSnapshot();
      } else showTab(shown());
    },
  };

  function showCompare(stage, s) {
    var others = samePage(s);
    var at = others.indexOf(s);
    var older = others[at + 1] || (at > 0 ? null : undefined);
    var before = S.before && others.some(function (o) { return o.id === S.before; }) ? S.before : older && older.id;
    // The oldest one is compared with the one after it.
    if (!before && others.length > 1) return C.compare(stage, s.id, others[at - 1].id, others, tools);
    C.compare(stage, before || null, s.id, others, tools);
  }

  function showPreview(stage, s) {
    var note = el("div", "tm-note");
    var now = L.button("btn", t("compareToday"), function () { compareNow(s.id, now); });
    note.append(
      el("p", null, t("previewNote", { when: when(s.takenAt) })),
      L.button("btn", t("openNow"), function () { open(s.url); }),
      now
    );
    stage.append(note, C.frame(s, open));
  }

  // ---------- The page with its scripts ----------

  // Nothing runs before the click on "Run", and it ends when the frame leaves the page.
  function showScripts(stage, s) {
    askOf(s, "scripts", stage, function (data) {
      var note = el("div", "tm-note");
      var body = el("div", "tm-live");
      var texts = data.files.filter(function (f) { return f.role === "document" || f.role === "script" || f.role === "style"; });
      // Goes up with each thing that is shown below, so that a late answer isn't added to it.
      var shows = 0;
      function clear() { shows++; body.textContent = ""; }
      var run = L.button("btn primary", t("scripts.run"), function () {
        // Asked again: the answer comes after a text that is being saved right now.
        askOf(s, "scripts", stage, function (now) {
          pick.value = "";
          clear();
          body.appendChild(C.running(s, now.run));
          run.textContent = t("scripts.again");
        });
      });
      var pick = el("select", "field");
      pick.setAttribute("aria-label", t("scripts.edit"));
      var none = el("option", null, t("scripts.edit"));
      none.value = "";
      pick.appendChild(none);
      texts.forEach(function (f) {
        var o = el("option", null, named(f));
        o.value = f.n;
        pick.appendChild(o);
      });
      function named(f) {
        return t("scripts." + f.role) + ": " + C.nameOf(f.url) + (f.edited ? " (" + t("scripts.edited") + ")" : "");
      }

      pick.addEventListener("change", function () {
        var file = texts.find(function (f) { return String(f.n) === pick.value; });
        clear();
        if (file) edit(file);
      });

      function edit(file) {
        var mine = shows;
        ask("script", { id: s.id, n: file.n }, function (answer) {
          if (mine !== shows || !body.isConnected) return;
          if (!answer) return body.appendChild(el("p", "list-empty", t("scripts.tooLong")));
          var text = el("textarea", "field tm-code tm-mono");
          text.spellcheck = false;
          text.wrap = "off";
          text.value = answer.text;
          text.setAttribute("aria-label", named(file));
          function write(value) {
            // Rust says no to more than 2 MB, but a message that is far longer never reaches it.
            if (value && value.length > 2 * 1024 * 1024) return toast(t("scripts.tooLong"));
            ask("editScript", { id: s.id, n: file.n, text: value }, function (done) {
              if (!done) return toast(t("failed"));
              file.edited = value !== null;
              back.disabled = !file.edited;
              pick.querySelector('option[value="' + file.n + '"]').textContent = named(file);
              if (value === null && mine === shows) { clear(); edit(file); }
              toast(t(value === null ? "scripts.restored" : "scripts.saved"));
            });
          }
          var back = L.button("btn", t("scripts.restore"), function () { write(null); });
          back.disabled = !file.edited;
          // Saved when the person leaves the text, however that happens. The original can always come back.
          text.addEventListener("change", function () { write(text.value); });
          var bar = el("div", "tm-tools");
          bar.append(back, el("span", "row-detail tm-mono", file.url));
          body.append(bar, text);
        });
      }

      note.append(el("p", null, t("scripts.note", { when: when(s.takenAt) })), pick, run);
      body.appendChild(el("p", "list-empty", t("scripts.idle")));
      stage.append(note, body);
    });
  }

  // ---------- Texts, pictures and links ----------

  function showRecover(stage, s) {
    var bar = el("div", "tm-tools");
    var body = el("div", "tm-body");
    bar.appendChild(C.choice("recover", S.shows, ["text", "images", "links"], function (v) {
      S.shows = v;
      showTab(s);
    }));
    stage.append(bar, body);
    ({ text: showTexts, images: showImages, links: showLinks })[S.shows](bar, body, s);
  }

  function finder(key, run) {
    var label = el("label", "list-search");
    var input = el("input");
    input.type = "search";
    input.spellcheck = false;
    input.placeholder = t(key);
    label.append(L.icon("search"), input);
    L.bindSearch(input, run);
    return label;
  }

  // `text` with every place where `query` is found marked.
  function marked(cls, text, query) {
    var box = el("p", cls);
    var low = text.toLowerCase(), what = query.toLowerCase(), at = 0;
    // A letter can have another length in lower case: then nothing is marked.
    if (what && low.length === text.length) {
      for (var i = low.indexOf(what); i !== -1; i = low.indexOf(what, at)) {
        box.append(text.slice(at, i), el("mark", null, text.slice(i, i + what.length)));
        at = i + what.length;
      }
    }
    box.append(text.slice(at));
    return box;
  }

  function showTexts(bar, body, s) {
    askOf(s, "text", body, function (blocks) {
      function draw(query) {
        body.textContent = "";
        var what = query.toLowerCase();
        var found = blocks.filter(function (b) { return b[1].toLowerCase().indexOf(what) !== -1; });
        var box = el("article", "tm-article");
        C.inParts(box, found, function (b) {
          var row = el("div", "tm-block k" + b[0]);
          var copyIt = action("copy", "copyBlock", function () { copy(b[1]); });
          row.append(marked(b[0] >= "1" && b[0] <= "6" ? "head" : "", b[1], query), copyIt);
          return row;
        });
        if (!found.length) box.appendChild(el("p", "list-empty", t(query ? "noMatch" : "noText")));
        body.appendChild(box);
      }
      bar.append(
        finder("findText", draw),
        action("copy", "copyAll", function () { ask("copyText", { id: s.id }, tellCopied); }, true),
        L.button("btn ghost", ".md", function () { ask("export", { id: s.id, as: "markdown" }, tellSaved); }),
        L.button("btn ghost", ".txt", function () { ask("export", { id: s.id, as: "text" }, tellSaved); })
      );
      bar.lastChild.title = bar.lastChild.previousSibling.title = t("download");
      draw("");
    });
  }

  function facts(image) {
    var out = [];
    if (image.width && image.height) out.push(image.width + "×" + image.height);
    if (image.bytes) out.push(L.formatBytes(image.bytes));
    return out.join(" · ");
  }

  function showImages(bar, body, s) {
    askOf(s, "images", body, function (images) {
      if (!images.length) return body.appendChild(el("p", "list-empty", t("noImages")));
      // Those that can be given back first.
      images.sort(function (a, b) { return Boolean(b.file) - Boolean(a.file); });
      var grid = el("div", "tm-grid");
      C.inParts(grid, images, function (image) {
        var card = el("figure", "tm-image");
        var look = L.button("tm-look", null, function () { enlarge(s, image); });
        look.disabled = !image.file;
        look.title = t("enlarge");
        look.appendChild(C.picture(image));
        var text = el("figcaption", "row-text");
        text.append(el("span", "row-title", image.alt || C.nameOf(image.url)), el("span", "row-detail tm-mono", facts(image)));
        text.title = image.url;
        var buttons = el("div", "tm-image-actions");
        if (image.file) buttons.appendChild(action("export", "saveImage", function () { saveImage(s, image); }));
        if (image.url) buttons.appendChild(action("copy", "copyUrl", function () { copy(image.url); }));
        card.append(look, text, buttons);
        return card;
      });
      body.appendChild(grid);
    });
  }

  function saveImage(s, image) { ask("saveImage", { id: s.id, hash: image.file }, tellSaved); }

  function enlarge(s, image) {
    modal(image.alt || C.nameOf(image.url), function (box, close) {
      box.classList.add("tm-large");
      var row = el("div", "modal-actions");
      var end = L.button("btn", t("close"), close);
      if (image.url) row.appendChild(L.button("btn", t("copyUrl"), function () { copy(image.url); }));
      row.append(L.button("btn", t("saveImage"), function () { saveImage(s, image); }), end);
      box.append(C.picture(image), el("p", "modal-desc tm-mono", [facts(image), image.url].filter(Boolean).join("\n")), row);
      return end;
    });
  }

  function showLinks(bar, body, s) {
    askOf(s, "links", body, function (links) {
      var kind = "all", query = "";
      function draw() {
        body.textContent = "";
        var what = query.toLowerCase();
        var found = links.filter(function (l) {
          return (kind === "all" || l.outside === (kind === "outside")) &&
            (l.text + " " + l.url).toLowerCase().indexOf(what) !== -1;
        });
        if (!found.length) return body.appendChild(el("p", "list-empty", t(links.length ? "noMatch" : "noLinks")));
        var list = el("div", "card list-card");
        C.inParts(list, found, function (l) {
          var row = el("div", "list-row");
          var href = L.safeHref(l.url);
          var main = el(href ? "a" : "span", "row-main");
          if (href) {
            main.href = href;
            main.title = t("openTab");
            main.addEventListener("click", function (e) { e.preventDefault(); open(href); });
          }
          var text = el("span", "row-text");
          text.append(el("span", "row-title", l.text || l.url), el("span", "row-detail tm-mono", l.url));
          main.appendChild(text);
          if (l.outside) main.appendChild(el("span", "row-meta", t("outside")));
          row.appendChild(main);
          if (href) row.appendChild(action("external", "openTab", function () { open(href); }));
          row.appendChild(action("copy", "copyLink", function () { copy(l.url); }));
          return row;
        });
        body.appendChild(list);
      }
      bar.append(
        finder("findLinks", function (q) { query = q; draw(); }),
        C.choice("which", kind, ["all", "inside", "outside"], function (v) { kind = v; draw(); }),
        action("export", "exportLinks", function () { ask("export", { id: s.id, as: "links" }, tellSaved); }, true)
      );
      draw();
    });
  }

  // ---------- Details ----------

  function showDetails(stage, s) {
    var list = el("dl", "facts tm-facts");
    function fact(key, value, more) {
      var row = el("div");
      var dd = el("dd");
      if (typeof value === "string") dd.appendChild(el("span", more || "", value));
      else dd.append.apply(dd, value);
      row.append(el("dt", null, t(key)), dd);
      list.appendChild(row);
    }
    fact("hash", [el("span", "tm-mono", s.hash), action("copy", "copyHash", function () { copy(s.hash); })]);
    fact("takenAt", when(s.takenAt));
    if (s.seenAt > s.takenAt) fact("seenAt", when(s.seenAt));
    fact("kind", t("kinds." + s.kind));
    fact("content", [many("lines", s.lines), many("links", s.links), many("images", s.images)].join(" · "));
    fact("rawSize", L.formatBytes(s.raw), "tm-mono");
    var less = s.raw ? " (−" + MB.percent(100 - s.size / s.raw * 100) + ")" : "";
    fact("packedSize", L.formatBytes(s.size) + less, "tm-mono");
    var shared = s.size ? " (" + t("shared", { part: MB.percent(100 - s.fresh / s.size * 100) }) + ")" : "";
    fact("newSize", L.formatBytes(s.fresh) + shared, "tm-mono");

    var note = el("form", "tm-note-form");
    var text = el("textarea", "field");
    text.value = s.note;
    text.maxLength = 500;
    text.rows = 2;
    text.placeholder = t("noteHint");
    text.setAttribute("aria-label", t("note"));
    var save = el("button", "btn", t("save"));
    save.type = "submit";
    save.disabled = true;
    text.addEventListener("input", function () { save.disabled = text.value.trim() === s.note; });
    note.append(text, save);
    note.addEventListener("submit", function (e) {
      e.preventDefault();
      save.disabled = true;
      ask("note", { id: s.id, text: text.value.trim() }, orFailed);
    });

    stage.append(list, el("h2", null, t("note")), note, el("h2", null, t("history", { site: s.domain })));
    var rows = el("div", "card list-card");
    C.inParts(rows, S.snapshots.slice().reverse(), function (o) {
      var row = L.button("list-row tm-past" + (o.id === s.id ? " chosen" : ""), null, function () { select(o.id); });
      var text = el("span", "row-text");
      text.append(el("span", "row-title", o.title || o.url), el("span", "row-detail tm-mono", pathOf(o.url)));
      row.append(el("span", "row-meta tm-mono", short(o.hash)), text, delta(o.delta), el("span", "row-meta", when(o.takenAt)));
      return row;
    });
    stage.appendChild(rows);
  }

  // ---------- Search ----------

  L.bindSearch($("search"), function (text) {
    S.query = text;
    showView();
    if (!text) return;
    ask("search", { text: text }, function (found) {
      if (S.query === text) showFound(found || [], text);
    });
  });

  function showFound(found, query) {
    var box = $("results");
    box.textContent = "";
    var what = query.toLowerCase();
    var sites = (S.domains || []).filter(function (d) { return d.name.toLowerCase().indexOf(what) !== -1; }).slice(0, 6);
    if (sites.length) {
      var row = el("div", "tm-sites");
      sites.forEach(function (d) {
        var b = L.button("btn", null, function () { leaveSearch(); choose(d.name, null, null); });
        b.append(site(d.url, d.name), el("span", null, d.name), el("span", "folder-count tm-mono", d.snapshots));
        row.appendChild(b);
      });
      box.appendChild(row);
    }
    var list = el("div", "card list-card");
    found.forEach(function (s) {
      var row = L.button("list-row tm-found", null, function () { goTo(s.id, "recover"); });
      var text = el("span", "row-text");
      text.append(marked("row-title", s.title || s.url, query), marked("row-detail tm-mono", s.url, query));
      if (s.around) text.appendChild(marked("tm-around", s.around, query));
      row.append(site(s.url, s.domain), text, el("span", "row-meta", when(s.takenAt)), el("span", "row-meta tm-mono", short(s.hash)));
      list.appendChild(row);
    });
    if (found.length) box.appendChild(list);
    else if (!sites.length) box.appendChild(el("p", "list-empty", t("noMatch")));
    askIcons(found.map(function (s) { return s.url; }));
  }

  function leaveSearch() {
    $("search").value = S.query = "";
    S.view = "pages";
    showBar();
    showView();
  }

  // Open a snapshot from anywhere. `before`: compare it with this one.
  function goTo(id, tab, before) {
    ask("snapshot", { id: id }, function (data) {
      if (!data) return toast(t("gone"));
      leaveSearch();
      choose(data.snapshot.domain, data.snapshot.page, id, tab);
      S.before = before || null;
    });
  }

  // ---------- Sessions ----------

  var sessions = { list: null, open: null, windows: null, picked: {} };

  function loadSessions() {
    ask("sessions", {}, function (list) {
      sessions.list = list || [];
      if (!sessions.list.some(function (s) { return s.id === sessions.open; })) sessions.open = null;
      showSessions();
    });
  }

  function showSessions() {
    var box = $("sessions-view");
    var name = box.querySelector("#session-name");
    var typed = name ? name.value : "";
    var had = name && document.activeElement === name;
    box.textContent = "";
    var form = el("form", "tm-save");
    var input = el("input", "field");
    input.id = "session-name";
    input.type = "text";
    input.maxLength = 80;
    input.value = typed;
    input.placeholder = t("sessionNameHint");
    input.setAttribute("aria-label", t("sessionName"));
    var save = el("button", "btn primary", t("saveSession"));
    save.type = "submit";
    form.append(input, save);
    form.addEventListener("submit", function (e) {
      e.preventDefault();
      ask("saveSession", { name: input.value.trim() }, function (answer) {
        toast(t(answer ? "sessionSaved" : "failed"));
        if (answer) input.value = "";
        loadSessions();
      });
    });
    box.append(form, el("p", "tm-about", t(S.prefs.sessions ? "sessionsNote" : "sessionsOff")));
    if (had) input.focus();

    if (!sessions.list || !sessions.list.length) {
      if (sessions.list) box.appendChild(el("p", "list-empty", t("noSessions")));
      return;
    }
    var key = null, group = null;
    sessions.list.forEach(function (s) {
      if (L.dayKey(s.savedAt) !== key) {
        key = L.dayKey(s.savedAt);
        group = el("section", "tm-track");
        group.appendChild(el("h2", null, day(s.savedAt)));
        box.appendChild(group);
      }
      group.appendChild(sessionRow(s));
    });
  }

  function sessionRow(s) {
    var here = sessions.open === s.id;
    var item = el("div", "tm-session" + (here ? " open" : "") + (s.manual ? " manual" : ""));
    var row = el("div", "tm-session-head");
    var b = L.button("row-main", null, function () { toggleSession(s.id); });
    b.setAttribute("aria-expanded", String(here));
    var dot = el("span", "tm-dot");
    if (s.pinned) dot.appendChild(L.icon("pin"));
    var text = el("span", "row-text");
    var about = [many("tabs", s.tabs)];
    if (s.groups) about.push(many("groups", s.groups));
    if (s.windows > 1) about.push(many("windows", s.windows));
    text.append(el("span", "row-title", s.name || t(s.manual ? "byYou" : "byItself")), el("span", "row-detail", about.join(" · ")));
    var diff = el("span", "tm-delta tm-mono");
    if (s.opened) diff.appendChild(el("span", "plus", many("opened", s.opened)));
    if (s.opened && s.closed) diff.append(" · ");
    if (s.closed) diff.appendChild(el("span", "minus", many("closed", s.closed)));
    b.append(dot, el("span", "row-meta tm-mono", L.timeLabel(s.savedAt)), text, diff, el("span", "row-meta tm-mono", short(s.hash)));
    var buttons = el("div", "tm-buttons");
    var pin = action("pin", s.pinned ? "unpin" : "pin", function () { ask("pinSession", { id: s.id, on: !s.pinned }, reload); });
    pin.classList.toggle("on", s.pinned);
    buttons.append(
      pin,
      action("edit", "rename", function () {
        askText(t("sessionName"), s.name, t("sessionNameHint"), 80, function (name) { ask("nameSession", { id: s.id, name: name }, reload); });
      }),
      action("trash", "delete", function () {
        confirm(t("deleteSession"), (s.name ? s.name + "\n" : "") + when(s.savedAt) + " · " + many("tabs", s.tabs), t("delete"), function () {
          ask("deleteSession", { id: s.id }, reload);
        });
      })
    );
    row.append(b, buttons);
    item.appendChild(row);
    if (here) item.appendChild(tree(s));
    return item;
  }

  function reload(answer) {
    orFailed(answer);
    loadSessions();
  }

  function toggleSession(id) {
    if (sessions.open === id) {
      sessions.open = null;
      return showSessions();
    }
    ask("session", { id: id }, function (windows) {
      if (!windows) return toast(t("failed"));
      sessions.open = id;
      sessions.windows = windows;
      sessions.picked = {};
      showSessions();
      askIcons([].concat.apply([], windows.map(function (w) { return w.tabs.map(function (tab) { return tab.url; }); })));
    });
  }

  function picks() {
    return Object.keys(sessions.picked).filter(function (k) { return sessions.picked[k]; }).map(function (k) {
      return k.split(" ").map(Number);
    });
  }

  // The windows of a session, their groups and tabs. Each can be picked.
  function tree(s) {
    var box = el("div", "tm-tree");
    var bar = el("div", "tm-tools");
    var note = el("span", "tm-about");
    function restore(to, only) {
      ask("restore", { id: s.id, to: to, picks: only || [] }, function (answer) {
        toast(answer ? many("restored", answer.tabs) : t("failed"));
      });
    }
    var chosen = L.button("btn", t("openPicked"), function () { restore("here", picks()); });
    var apart = L.button("btn", t("openPickedApart"), function () { restore("newWindow", picks()); });
    bar.append(
      L.button("btn primary", t("restoreNew"), function () { restore("newWindow"); }),
      L.button("btn", t("restoreReplace"), function () {
        confirm(t("restoreReplace"), t("replaceNote"), t("replace"), function () { restore("replace"); });
      }),
      chosen, apart, note
    );
    function count() {
      var n = picks().length;
      chosen.disabled = apart.disabled = !n;
      note.textContent = n ? many("picked", n) : t("pickNote");
    }
    function check(keys, title) {
      var input = el("input", "check");
      input.type = "checkbox";
      input.dataset.keys = keys.join(",");
      input.setAttribute("aria-label", title);
      input.addEventListener("change", function () {
        keys.forEach(function (k) { sessions.picked[k] = input.checked; });
        sync();
      });
      return input;
    }
    function sync() {
      box.querySelectorAll("input.check").forEach(function (input) {
        input.checked = input.dataset.keys.split(",").every(function (k) { return sessions.picked[k]; });
      });
      count();
    }
    box.appendChild(bar);
    sessions.windows.forEach(function (w, wi) {
      if (sessions.windows.length > 1) box.appendChild(el("h3", null, t("window", { n: wi + 1 })));
      var last = null;
      w.tabs.forEach(function (tab, ti) {
        var group = tab.group == null ? null : (w.groups || [])[tab.group];
        if (group && tab.group !== last) {
          var keys = [];
          w.tabs.forEach(function (o, oi) { if (o.group === tab.group) keys.push(wi + " " + oi); });
          var head = el("label", "tm-group");
          head.style.setProperty("--group", "var(--group-" + group.color + ")");
          head.append(check(keys, group.name || t("group")), el("span", "tm-color"), el("span", null, group.name || t("group")), el("span", "folder-count tm-mono", keys.length));
          box.appendChild(head);
        }
        last = tab.group;
        var row = el("label", "tm-leaf" + (group ? " grouped" : ""));
        if (group) row.style.setProperty("--group", "var(--group-" + group.color + ")");
        var text = el("span", "row-text");
        text.append(el("span", "row-title", tab.title || tab.url), el("span", "row-detail tm-mono", tab.url));
        row.append(check([wi + " " + ti], tab.title || tab.url), site(tab.url, tab.title), text);
        if (tab.pinned) row.appendChild(el("span", "row-meta", t("pinnedTab")));
        if (w.split && (w.split.primary === ti || w.split.secondary === ti)) row.appendChild(el("span", "row-meta", t("splitTab")));
        box.appendChild(row);
      });
    });
    sync();
    return box;
  }

  // ---------- Start ----------

  document.querySelectorAll('input[name="view"]').forEach(function (i) {
    i.addEventListener("change", function () {
      S.view = i.value;
      if (S.query) $("search").value = S.query = "";
      showView();
      if (S.view === "sessions") loadSessions();
    });
  });
  document.querySelectorAll('input[name="mode"]').forEach(function (i) {
    i.addEventListener("change", function () { ask("mode", { mode: i.value }); });
  });
  L.bindSearch($("filter"), showDomains);
  if (pages.settings) $("to-settings").href = pages.settings + "#timemachine";

  // `#snapshot=12`, `#compare=12`, `#url=https%3A%2F%2F…`, `#sessions`
  function route() {
    var at = location.hash.slice(1);
    var eq = at.indexOf("=");
    var name = eq < 0 ? at : at.slice(0, eq), value = at.slice(eq + 1);
    if (name === "sessions") {
      S.view = "sessions";
      showBar();
      showView();
      loadSessions();
    } else if (name === "snapshot" || name === "compare") {
      goTo(Number(value) || 0, name === "compare" ? "compare" : "preview");
    } else if (name === "url") {
      var url;
      try { url = decodeURIComponent(value); } catch (_) { return; }
      ask("find", { url: url }, function (found) {
        if (!found || found.id === null) return toast(t("nothingOfPage"));
        leaveSearch();
        choose(found.domain, found.page, found.id);
      });
    }
  }
  window.addEventListener("hashchange", route);

  var ready = false;
  var again;
  L.initPage("timeMachine", function () {
    showBar();
    showView();
    if (!S.domains) return;
    showDomains();
    showHead();
    showLine();
    showSnapshot();
    if (sessions.list) showSessions();
    if (S.query) $("search").dispatchEvent(new Event("input"));
  }, function (msg) {
    if (msg.type === "timeMachine") {
      var done = waiting[msg.n];
      delete waiting[msg.n];
      if (done) done(msg.ok ? msg.data : null);
    } else if (msg.type === "state") {
      S.prefs = msg.prefs;
      S.isPrivate = msg.isPrivate;
      showBar();
      showView();
      if (S.domains) {
        showDomains();
        showHead();
      }
      if (ready) return;
      ready = true;
      load();
      if (location.hash) route();
    } else if (msg.type === "timeMachineChanged") {
      clearTimeout(again);
      again = setTimeout(load, 120);
    } else if (msg.type === "icons") {
      takeIcons(msg.icons);
    } else if (msg.type === "privateRefused") {
      toast(t("private"));
    }
  });
  MB.send({ cmd: "getState" });
})();
