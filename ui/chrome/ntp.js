// The New Tab page. The top bar draws it, so a new tab needs no view of its own. What a person
// doesn't use isn't in the page either: the drawer, the form, the notes, the summary, a pattern and
// the picture are made when they are first wanted.
(function () {
  "use strict";

  var MB = window.MB;
  var NT = MB.newTab;
  var $ = function (id) { return document.getElementById(id); };

  var ICON_CLOSE = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="m4.5 4.5 7 7m0-7-7 7"/></svg>';
  var ICON_DOWN = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="m4.5 6.5 3.5 3.5 3.5-3.5"/></svg>';
  var ICON_BEFORE = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M9.5 4 5.5 8l4 4"/></svg>';
  var ICON_AFTER = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="m6.5 4 4 4-4 4"/></svg>';
  var ICON_PRIVATE = '<svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path d="M2 7.5h12M4.3 7.5 5.4 3.5h5.2l1.1 4M7.2 11.2h1.6"/><circle cx="5.2" cy="11.2" r="2"/><circle cx="10.8" cy="11.2" r="2"/></svg>';
  var MAX_LINKS = 12;
  var MB_SIZE = 1024 * 1024;

  // Used only until Rust says what the person chose: it sends every preference, and gets them all back.
  var DEFAULT_PREFS = {
    page: "own", backgroundMode: "solid", showBrand: true, showSearch: true, showLinks: true,
    linksColumns: 4, linksShape: "rounded", linksSize: "medium", clock24h: true, greetingText: "",
  };

  var prefs = DEFAULT_PREFS;
  var links = [];
  var editing = false;
  // The links stay in the page while it is hidden; true when they have to be drawn again (first use,
  // edit mode left behind, new language).
  var linksStale = true;
  var shown = false;
  var lastInfo = null;
  var lastPrivate = null;
  var backdrop = ""; // what `ntp-bg` holds: the name of a pattern or the address of the picture
  var searchTab = null; // the tab whose search the box shows
  var clockTimer = null;
  var saveTimer = null;
  var lastNotes = "";
  var notesTimer = null;
  var notesDirty = false;
  var dragIndex = -1;
  var formLink = null; // the link in the form; null for a new one
  var formColor = null;
  var enginesKey = "";
  var summary = null; // [blocked, bytes]

  // Always there.
  var ntpEl = $("ntp");
  var innerEl = $("ntp-inner");
  var bgEl = $("ntp-bg");
  var clockEl = $("ntp-clock");
  var dateEl = $("ntp-date");
  var greetingEl = $("ntp-greeting");
  var wordmarkEl = $("wordmark");
  var searchEl = $("ntp-search");
  var engineBoxEl = $("ntp-engine-box");
  var engineEl = $("ntp-engine");
  var queryEl = $("ntp-query");
  var clearEl = $("ntp-clear");
  var kbdEl = $("ntp-kbd");
  var linksHeaderEl = $("links-header");
  var linksEl = $("links");
  var addLinkBtn = $("add-link");
  var editLinksBtn = $("edit-links");
  var cornerZoneEl = $("ntp-corner-zone");

  // Made on first use.
  var form = null;
  var notes = null;
  var summaryEl = null;
  var privateEl = null;
  var drawer = null;

  function setText(el, text) {
    if (el.textContent !== text) el.textContent = text;
  }

  function make(tag, className, html) {
    var el = document.createElement(tag);
    el.className = className;
    el.innerHTML = html;
    MB.applyI18n(el);
    return el;
  }

  function syncBrand() {
    var version = MB.meta.displayVersion || MB.meta.version || "";
    $("wordmark-text").textContent = MB.meta.appName || "";
    $("wordmark-version").textContent = version;
    $("wordmark-version").hidden = !version;
    // The person may have given these keys to a command, which gets them first.
    var keys = MB.isMac ? "\u2318K" : "Ctrl+K";
    var taken = Object.keys(MB.meta.keys || {}).some(function (command) { return MB.meta.keys[command] === keys; });
    kbdEl.textContent = taken ? "" : keys;
    syncKeysHint();
  }

  syncBrand();

  // ------------------------------------------------------------------
  // Preferences
  // ------------------------------------------------------------------

  function sendPrefs() {
    clearTimeout(saveTimer);
    saveTimer = null;
    MB.send({ cmd: "saveNewTabPrefs", prefs: prefs });
  }

  // `later`: a slider or a text, saved when it rests.
  function savePrefs(patch, later) {
    prefs = Object.assign({}, prefs, patch);
    applyPrefs();
    syncDrawer();
    clearTimeout(saveTimer);
    if (later) saveTimer = setTimeout(sendPrefs, 220);
    else sendPrefs();
  }

  function applyPrefs() {
    // A private window has a page of its own, with nothing of the person on it.
    var own = !lastPrivate;
    var blank = own && prefs.page === "blank";
    innerEl.hidden = blank;
    ntpEl.dataset.cols = String(prefs.linksColumns);
    ntpEl.dataset.shape = prefs.linksShape;
    ntpEl.dataset.size = prefs.linksSize;
    applyBackdrop(own && !blank ? prefs.backgroundMode : "solid");

    var clock = own && !!prefs.showClock;
    clockEl.hidden = !clock;
    dateEl.hidden = !(clock && prefs.showDate);
    greetingEl.hidden = !(own && prefs.showGreeting);
    wordmarkEl.hidden = own && (clock || !!prefs.showGreeting || !prefs.showBrand);
    syncClock();

    searchEl.hidden = own && !prefs.showSearch;
    var showLinks = own && !!prefs.showLinks;
    linksHeaderEl.hidden = linksEl.hidden = !showLinks;
    if (!showLinks) closeForm();
    showNotes(own && !!prefs.showNotes);
    showSummaryLine(own && !blank && !!prefs.showSummary);
    cornerZoneEl.hidden = !own || !!prefs.hideCustomizeTrigger;
  }

  // ------------------------------------------------------------------
  // Background
  // ------------------------------------------------------------------

  function applyBackdrop(mode) {
    var url = mode === "image" && lastInfo && lastInfo.wallpaperUrl;
    if (mode === "image" && !url) mode = "solid";
    ntpEl.dataset.bg = mode;
    ntpEl.dataset.grad = String(prefs.gradientPreset || 0);
    ntpEl.dataset.fit = prefs.imageFit || "cover";
    ntpEl.style.setProperty("--ntp-dim", String((prefs.imageDim || 0) / 100));
    ntpEl.style.setProperty("--ntp-at", (prefs.imagePosition === undefined ? 50 : prefs.imagePosition) + "%");

    var wanted = mode === "pattern" ? prefs.pattern : url || "";
    if (wanted === backdrop) return;
    backdrop = wanted;
    if (mode === "pattern") bgEl.innerHTML = NT.pattern(wanted);
    else if (url) showPicture(url);
    else bgEl.replaceChildren();
  }

  // The picture before stays until this one is ready, so a change of blur doesn't flash.
  function showPicture(url) {
    var image = new Image();
    image.alt = "";
    image.src = url;
    image.decode().catch(function () {}).then(function () {
      if (backdrop === url) bgEl.replaceChildren(image);
    });
  }

  // ------------------------------------------------------------------
  // Clock, date and greeting. One timer, only while the page is on screen.
  // ------------------------------------------------------------------

  var formats = {};

  function format(name, options) {
    var key = name + MB.meta.language;
    if (!formats[key]) formats[key] = new Intl.DateTimeFormat(MB.meta.language || undefined, options);
    return formats[key];
  }

  function renderTime() {
    var now = new Date();
    if (!clockEl.hidden) {
      var use24h = prefs.clock24h !== false;
      setText(clockEl, format("time" + use24h + !!prefs.clockSeconds, {
        hour: use24h ? "2-digit" : "numeric",
        minute: "2-digit",
        second: prefs.clockSeconds ? "2-digit" : undefined,
        hourCycle: use24h ? "h23" : "h12",
      }).format(now));
    }
    if (!dateEl.hidden) setText(dateEl, format("date", { weekday: "long", day: "numeric", month: "long" }).format(now));
    if (!greetingEl.hidden) {
      var hour = now.getHours();
      var hello = MB.t(hour < 12 ? "newtab.greetingMorning" : hour < 18 ? "newtab.greetingAfternoon" : "newtab.greetingEvening");
      var name = (prefs.greetingText || "").trim();
      setText(greetingEl, name ? hello + ", " + name : hello);
    }
  }

  function syncClock() {
    clearTimeout(clockTimer);
    clockTimer = null;
    if (!shown || document.hidden || (clockEl.hidden && greetingEl.hidden)) return;
    renderTime();
    var step = !clockEl.hidden && prefs.clockSeconds ? 1000 : 60000;
    clockTimer = setTimeout(syncClock, step - (Date.now() % step) + 10);
  }

  document.addEventListener("visibilitychange", syncClock);

  // ------------------------------------------------------------------
  // Search box
  // ------------------------------------------------------------------

  // Suggestions work as in the address bar (app.js): Rust owns the list and answers in `setSuggestions`.
  var SUGGEST_LIMIT = 512;
  var typed = ""; // the text of the person, without the completed part
  var suggestions = [];
  var selected = -1;
  var listAsked = false;
  var completion = null; // the answer for the text in the box, `ghost` the same while the box shows it
  var ghost = null;
  var completes = true; // the setting
  var mayComplete = false; // the last change was a typed character
  var composing = false;
  var blurTimer = null;

  function forgetSuggestions() {
    suggestions = [];
    selected = -1;
    completion = ghost = null;
  }

  // The clear button takes the place of the shortcut hint while there is text.
  function setSearch(text) {
    forgetSuggestions();
    queryEl.value = typed = text;
    syncSearchClear();
  }

  function saveSearch() {
    MB.sendDraft(searchTab, "search", typed || null);
  }

  function showTyped() {
    ghost = null;
    if (queryEl.value === typed) return;
    queryEl.value = typed;
    if (document.activeElement === queryEl) queryEl.setSelectionRange(typed.length, typed.length);
  }

  // Show the completed address, its new part selected: the next key replaces it.
  function showGhost() {
    ghost = null;
    if (!completion || !mayComplete || composing || !MB.continues(completion.text, typed)) return;
    if (queryEl.value !== typed || queryEl.selectionStart !== typed.length) return;
    ghost = { text: typed + completion.text.slice(typed.length), url: completion.url };
    queryEl.value = ghost.text;
    queryEl.setSelectionRange(typed.length, ghost.text.length);
  }

  // The completed address becomes what was typed.
  function acceptGhost() {
    ghost = completion = null;
    mayComplete = false;
    typed = queryEl.value;
    saveSearch();
  }

  function askSuggestions() {
    var text = typed.length > SUGGEST_LIMIT ? "" : typed;
    if (!text.trim() && !listAsked) return; // nothing to close
    listAsked = !!text.trim();
    var r = searchEl.getBoundingClientRect();
    MB.send({ cmd: "suggest", text: text, x: r.left, y: r.bottom, width: r.width, inline: mayComplete });
  }

  function closeSuggestions() {
    // Asking for nothing closes the list, also one that is still on its way.
    if (listAsked) MB.send({ cmd: "suggest", text: "", x: 0, y: 0, width: 0, inline: false });
    listAsked = false;
    showTyped();
    forgetSuggestions();
  }

  function moveSelection(delta) {
    selected = (selected + delta + suggestions.length) % suggestions.length;
    showTyped();
    if (selected > 0) queryEl.value = suggestions[selected].url;
    else showGhost();
    MB.send({ cmd: "suggestSelect", index: selected });
  }

  function onSearchInput(e) {
    typed = queryEl.value;
    selected = -1;
    ghost = null;
    // Only typing is completed: not what Backspace, Delete, Undo or a paste leaves.
    mayComplete = !composing && completes &&
      (!e || /^insert(Text|CompositionText|FromComposition)$/.test(e.inputType));
    syncSearchClear();
    saveSearch();
    if (completion && !MB.continues(completion.text, typed)) completion = null;
    showGhost();
    askSuggestions();
  }

  function syncSearchClear() {
    clearEl.hidden = queryEl.value.length === 0;
    syncKeysHint();
  }

  function syncKeysHint() {
    kbdEl.hidden = queryEl.value.length > 0 || !kbdEl.textContent;
  }

  function clearSearch() {
    closeSuggestions();
    setSearch("");
    saveSearch();
  }

  queryEl.addEventListener("input", onSearchInput);
  queryEl.addEventListener("compositionstart", function () { composing = true; });
  queryEl.addEventListener("compositionend", function () {
    composing = false;
    if (queryEl.value) onSearchInput(null);
  });

  // A click puts the caret in the completed address. The list comes with the first letter.
  queryEl.addEventListener("mousedown", function () {
    if (ghost) acceptGhost();
    MB.send({ cmd: "prepareOverlay" });
  });

  queryEl.addEventListener("focus", function () { clearTimeout(blurTimer); });
  queryEl.addEventListener("blur", function (e) {
    clearTimeout(blurTimer);
    // The address bar asks for a list of its own: closing this one later would close that one.
    if (e.relatedTarget && e.relatedTarget.id === "address") {
      closeSuggestions();
      return;
    }
    // A click on a suggestion moves focus to the list first; give it time.
    blurTimer = setTimeout(function () {
      if (document.activeElement !== queryEl || !document.hasFocus()) closeSuggestions();
    }, 220);
  });

  queryEl.addEventListener("keydown", function (e) {
    if (composing || e.isComposing) return; // the keys are for the input method
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && suggestions.length) {
      e.preventDefault();
      moveSelection(e.key === "ArrowDown" ? 1 : -1);
    } else if (ghost && /^(Arrow(Left|Right)|Home|End)$/.test(e.key)) {
      acceptGhost();
      if (e.shiftKey || !/^(ArrowRight|End)$/.test(e.key)) return; // the caret goes where the key says
      e.preventDefault();
      queryEl.setSelectionRange(typed.length, typed.length);
      askSuggestions();
    } else if (e.key === "Escape" && queryEl.value) {
      e.preventDefault();
      e.stopPropagation();
      mayComplete = false;
      if (suggestions.length || ghost) closeSuggestions();
      else clearSearch();
    }
  });

  clearEl.addEventListener("click", function () {
    clearSearch();
    queryEl.focus();
  });

  kbdEl.addEventListener("click", function () { queryEl.focus(); });

  searchEl.addEventListener("submit", function (e) {
    e.preventDefault();
    var q = queryEl.value.trim();
    if (selected > 0 && suggestions[selected]) q = suggestions[selected].url;
    else if (ghost) q = ghost.url;
    if (!q) return;
    clearSearch();
    MB.send({ cmd: "navigate", input: q });
  });

  // The magnifier is also the list of search engines.
  function syncEngines(engines) {
    engineBoxEl.hidden = !engines.length;
    var key = JSON.stringify(engines);
    if (key === enginesKey) return;
    enginesKey = key;
    engineEl.replaceChildren();
    engines.forEach(function (engine) {
      var option = document.createElement("option");
      option.textContent = engine.name;
      option.selected = engine.on;
      engineEl.appendChild(option);
      if (engine.on) engineBoxEl.title = MB.t("newtab.searchWith", { name: engine.name });
    });
    engineEl.setAttribute("aria-label", engineBoxEl.title);
  }

  engineEl.addEventListener("change", function () {
    var engine = lastInfo && lastInfo.engines[engineEl.selectedIndex];
    if (!engine) return;
    MB.send({ cmd: "setSearchEngine", engine: engine.engine, url: engine.url || "" });
    queryEl.focus();
  });

  // ------------------------------------------------------------------
  // Quick links: open, add, edit, sort
  // ------------------------------------------------------------------

  // White or black, whatever reads on the colour that the person picked.
  function inkOn(color) {
    return MB.contrastRatio(color, "#ffffff") >= 3 ? "#ffffff" : "#14171d";
  }

  function plate(link) {
    var mono = document.createElement("span");
    mono.className = "mono";
    var own = !link.color && /\/ql\/([a-z]+)\.svg$/.exec(link.favicon || "");
    if (own) {
      mono.innerHTML = '<svg class="mark ' + own[1] + '" aria-hidden="true"><use href="#ql-' + own[1] + '"/></svg>';
      return mono;
    }
    var letter = document.createElement("span");
    letter.className = "mono-letter";
    letter.textContent = MB.monogram(link.title, link.url);
    mono.appendChild(letter);
    if (link.color) {
      mono.classList.add("tinted");
      mono.style.setProperty("--tint", link.color);
      mono.style.setProperty("--ink", inkOn(link.color));
      return mono;
    }
    mono.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(link.url) || link.title)));
    if (link.favicon) {
      var img = document.createElement("img");
      img.alt = "";
      img.decoding = "async";
      img.loading = "lazy";
      img.addEventListener("load", function () { mono.classList.add("img-ok"); });
      img.addEventListener("error", function () { img.remove(); });
      img.src = link.favicon;
      mono.appendChild(img);
    }
    return mono;
  }

  function linkEl(link, index) {
    var a = document.createElement("a");
    a.className = "link";
    a.href = link.url;
    a.title = editing ? MB.t("newtab.editLink") : link.url;
    a.draggable = true;
    var name = document.createElement("span");
    name.className = "name";
    name.textContent = link.title;
    a.appendChild(plate(link));
    a.appendChild(name);
    if (editing) {
      var remove = document.createElement("button");
      remove.className = "remove";
      remove.type = "button";
      remove.innerHTML = ICON_CLOSE;
      remove.title = MB.t("newtab.remove");
      remove.setAttribute("aria-label", MB.t("newtab.remove") + ": " + link.title);
      remove.addEventListener("click", function (e) {
        e.preventDefault();
        e.stopPropagation();
        if (e.detail > 1) return; // a double click: the next link is here now
        closeForm();
        links.splice(index, 1);
        saveLinks();
      });
      a.appendChild(remove);
    }
    a.addEventListener("dragstart", function (e) {
      dragIndex = index;
      a.classList.add("dragging");
      if (e.dataTransfer) {
        e.dataTransfer.effectAllowed = "move";
        e.dataTransfer.setData("text/plain", String(index));
      }
    });
    a.addEventListener("dragover", function (e) {
      if (dragIndex < 0 || dragIndex === index) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
      a.classList.add("drag-over");
    });
    a.addEventListener("dragleave", function () { a.classList.remove("drag-over"); });
    a.addEventListener("drop", function (e) {
      if (dragIndex < 0) return;
      e.preventDefault();
      var from = dragIndex;
      dragIndex = -1;
      moveLink(from, index);
    });
    a.addEventListener("dragend", function () {
      dragIndex = -1;
      linksEl.querySelectorAll(".dragging, .drag-over").forEach(function (node) {
        node.classList.remove("dragging", "drag-over");
      });
    });
    a.addEventListener("click", function (e) {
      e.preventDefault();
      if (editing) openForm(index);
      else MB.openLink(e, link.url);
    });
    a.addEventListener("auxclick", function (e) {
      if (e.button === 1 && !editing) MB.openLink(e, link.url);
    });
    return a;
  }

  function renderLinks() {
    var frag = document.createDocumentFragment();
    links.forEach(function (link, index) { frag.appendChild(linkEl(link, index)); });
    linksEl.replaceChildren(frag);
    linksStale = false;
    addLinkBtn.hidden = links.length >= MAX_LINKS;
    editLinksBtn.hidden = links.length === 0 && !editing;
    setText(editLinksBtn, MB.t(editing ? "newtab.done" : "newtab.edit"));
  }

  function saveLinks() {
    renderLinks();
    MB.send({
      cmd: "saveQuickLinks",
      links: links.map(function (l) { return { title: l.title, url: l.url, color: l.color || null }; }),
    });
  }

  function moveLink(from, to) {
    if (from === to || from < 0 || from >= links.length || to < 0 || to >= links.length) return;
    links.splice(to, 0, links.splice(from, 1)[0]);
    saveLinks();
    if (form) syncForm();
  }

  function sameLinks(a, b) {
    return a.length === b.length && a.every(function (link, i) {
      return ["url", "title", "favicon", "color"].every(function (key) { return (link[key] || "") === (b[i][key] || ""); });
    });
  }

  function looksLikeUrl(text) {
    return /^(https?:\/\/)?[^\s/?#]+\.[^\s/?#]{2,}([/?#]\S*)?$/i.test(text) || /^(https?:\/\/)?localhost(:\d+)?/i.test(text);
  }

  function ensureForm() {
    if (form) return;
    var el = make("form", "link-form",
      '<input class="field" id="link-title" type="text" maxlength="40" data-i18n-placeholder="newtab.linkTitle">' +
      '<input class="field" id="link-url" type="text" spellcheck="false" data-i18n-placeholder="newtab.linkUrlPlaceholder">' +
      '<div class="link-form-row">' +
        '<div class="link-colors" id="link-colors" role="radiogroup" data-i18n-title="newtab.linkColor">' +
          '<button type="button" class="link-color none" role="radio" data-color="" data-i18n-title="newtab.linkColorNone">' + ICON_CLOSE + "</button>" +
          Object.keys(MB.ACCENTS).map(function (name) {
            return '<button type="button" class="link-color" role="radio" data-color="' + MB.ACCENTS[name] + '" aria-label="' + MB.ACCENTS[name] + '"></button>';
          }).join("") +
        "</div>" +
        '<button type="button" class="icon-btn" id="link-before" data-i18n-title="newtab.moveBefore">' + ICON_BEFORE + "</button>" +
        '<button type="button" class="icon-btn" id="link-after" data-i18n-title="newtab.moveAfter">' + ICON_AFTER + "</button>" +
        '<button class="ghost-btn" type="button" id="link-cancel" data-i18n="newtab.cancel"></button>' +
        '<button class="primary-btn" type="submit" data-i18n="newtab.save"></button>' +
      "</div>");
    el.id = "link-form";
    el.autocomplete = "off";
    el.hidden = true;
    linksEl.insertAdjacentElement("afterend", el);
    form = {
      el: el,
      title: el.querySelector("#link-title"),
      url: el.querySelector("#link-url"),
      before: el.querySelector("#link-before"),
      after: el.querySelector("#link-after"),
      colors: Array.from(el.querySelectorAll(".link-color")),
    };
    form.colors.forEach(function (btn) {
      if (btn.dataset.color) btn.style.setProperty("--tint", btn.dataset.color);
      btn.addEventListener("click", function () {
        formColor = btn.dataset.color || null;
        syncForm();
      });
    });
    form.before.addEventListener("click", function () { shiftLink(-1); });
    form.after.addEventListener("click", function () { shiftLink(1); });
    form.url.addEventListener("input", function () { form.url.classList.remove("invalid"); });
    el.querySelector("#link-cancel").addEventListener("click", closeForm);
    el.addEventListener("submit", function (e) {
      e.preventDefault();
      var url = form.url.value.trim();
      if (!looksLikeUrl(url)) {
        form.url.classList.add("invalid");
        form.url.title = MB.t("newtab.invalidUrl");
        form.url.focus();
        return;
      }
      var link = { title: form.title.value.trim(), url: url, color: formColor };
      if (formLink && formLink.url === url) link.favicon = formLink.favicon;
      if (formLink) links[links.indexOf(formLink)] = link;
      else links.push(link);
      closeForm();
      saveLinks();
    });
  }

  function syncForm() {
    form.before.hidden = form.after.hidden = !formLink;
    form.before.disabled = links[0] === formLink;
    form.after.disabled = links[links.length - 1] === formLink;
    form.colors.forEach(function (btn) {
      btn.setAttribute("aria-checked", String((btn.dataset.color || null) === formColor));
    });
  }

  function shiftLink(by) {
    var at = links.indexOf(formLink);
    moveLink(at, at + by);
  }

  // The links came again, as new objects: the form stays with its link, or closes when it is gone.
  function followLink() {
    if (!formLink) return;
    var same = links.filter(function (link) { return link.url === formLink.url && link.title === formLink.title; })[0];
    if (!same) return closeForm();
    formLink = same;
    syncForm();
  }

  // `index`: the link to edit, or -1 for a new one.
  function openForm(index) {
    ensureForm();
    formLink = links[index] || null;
    var link = formLink || { title: "", url: "", color: null };
    formColor = link.color || null;
    form.title.value = link.title;
    form.url.value = link.url;
    form.url.classList.remove("invalid");
    form.el.hidden = false;
    syncForm();
    form.title.focus();
  }

  function closeForm() {
    if (form) form.el.hidden = true;
    formLink = null;
  }

  addLinkBtn.addEventListener("click", function () { openForm(-1); });

  editLinksBtn.addEventListener("click", function () {
    editing = !editing;
    closeForm();
    renderLinks();
  });

  // ------------------------------------------------------------------
  // Quick notes: plain text in the profile, saved when the typing rests
  // ------------------------------------------------------------------

  function flushNotesSave() {
    clearTimeout(notesTimer);
    notesTimer = null;
    if (!notesDirty) return;
    notesDirty = false;
    MB.send({ cmd: "saveNotes", text: notes.input.value });
  }

  function showNotes(on) {
    if (on && !notes) {
      var card = make("section", "ntp-notes",
        '<button type="button" class="ntp-notes-toggle" id="ntp-notes-toggle" aria-controls="ntp-notes"><span data-i18n="newtab.notesTitle"></span>' + ICON_DOWN + "</button>" +
        '<textarea id="ntp-notes" class="ntp-notes-input" rows="4" maxlength="16384" aria-labelledby="ntp-notes-toggle" data-i18n-placeholder="newtab.notesPlaceholder"></textarea>');
      card.id = "ntp-notes-card";
      innerEl.appendChild(card);
      notes = { card: card, toggle: card.querySelector("#ntp-notes-toggle"), input: card.querySelector("#ntp-notes") };
      notes.input.value = lastNotes;
      notes.toggle.addEventListener("click", function () { savePrefs({ notesCollapsed: !prefs.notesCollapsed }); });
      notes.input.addEventListener("input", function () {
        notesDirty = true;
        lastNotes = notes.input.value;
        clearTimeout(notesTimer);
        notesTimer = setTimeout(flushNotesSave, 400);
      });
      notes.input.addEventListener("blur", flushNotesSave);
    }
    if (!notes) return;
    notes.card.hidden = !on;
    notes.input.hidden = !!prefs.notesCollapsed;
    notes.toggle.setAttribute("aria-expanded", String(!prefs.notesCollapsed));
  }

  // ------------------------------------------------------------------
  // What was blocked and saved so far
  // ------------------------------------------------------------------

  function showSummaryLine(on) {
    if (on && !summaryEl) {
      summaryEl = make("button", "ntp-summary", "");
      summaryEl.type = "button";
      summaryEl.addEventListener("click", function () { MB.send({ cmd: "openPage", page: "stats" }); });
      linksEl.insertAdjacentElement("afterend", summaryEl);
    }
    if (on && !summary) {
      summary = [];
      MB.send({ cmd: "getNewTabSummary" });
    }
    if (summaryEl) summaryEl.hidden = !on || !summary.length;
  }

  function writeSummary() {
    var number = function (n, digits) { return n.toLocaleString(MB.meta.language, { maximumFractionDigits: digits }); };
    var megabytes = summary[1] / MB_SIZE;
    var size = megabytes < 1024 ? MB.t("newtab.megabytes", { n: number(megabytes, 0) }) : MB.t("newtab.gigabytes", { n: number(megabytes / 1024, 1) });
    summaryEl.textContent = MB.plural("newtab.summaryBlocked", summary[0], { count: number(summary[0], 0) }) + " · " + MB.t("newtab.summaryMemory", { size: size });
    summaryEl.title = MB.t("newtab.summaryHint");
  }

  // ------------------------------------------------------------------
  // Private window
  // ------------------------------------------------------------------

  function showPrivate(on) {
    if (on && !privateEl) {
      privateEl = make("section", "ntp-private",
        "<h2>" + ICON_PRIVATE + '<span data-i18n="newtab.privateTitle"></span></h2>' +
        '<p data-i18n="newtab.privateSubtitle"></p>' +
        '<div class="ntp-private-grid">' +
          '<div><h3 data-i18n="newtab.privateProtectsTitle"></h3><p data-i18n="newtab.privateProtectsList"></p></div>' +
          '<div><h3 data-i18n="newtab.privateLimitsTitle"></h3><p data-i18n="newtab.privateLimitsList"></p></div>' +
        "</div>" +
        '<p data-i18n="newtab.privateProtectionsActive"></p>');
      privateEl.id = "ntp-private";
      innerEl.appendChild(privateEl);
    }
    if (privateEl) privateEl.hidden = !on;
  }

  // ------------------------------------------------------------------
  // Customize drawer. Every control names its preference in `data-pref`, and a row that only matters
  // with some others says so in `data-needs` ("showClock", "backgroundMode=image").
  // ------------------------------------------------------------------

  function needs(rule) {
    return rule ? ' data-needs="' + rule + '"' : "";
  }

  function segments(pref, label, options, rule) {
    return '<div class="ntp-field"' + needs(rule) + '><div class="ntp-drawer-label" id="ntp-label-' + pref + '" data-i18n="newtab.' + label + '"></div>' +
      '<div class="ntp-seg" role="radiogroup" aria-labelledby="ntp-label-' + pref + '">' +
      options.map(function (o) {
        var text = typeof o === "number" ? ">" + o : ' data-i18n="newtab.' + o[1] + '">';
        return '<label><input type="radio" name="ntp-' + pref + '" data-pref="' + pref + '" value="' + (typeof o === "number" ? o : o[0]) + '"><span' + text + "</span></label>";
      }).join("") + "</div></div>";
  }

  function toggle(pref, label, rule, hint) {
    return '<label class="ntp-toggle-row"' + needs(rule) + '><span><span data-i18n="newtab.' + label + '"></span>' +
      (hint ? '<span class="ntp-toggle-hint" data-i18n="newtab.' + hint + '"></span>' : "") +
      '</span><input data-pref="' + pref + '" class="switch" type="checkbox"></label>';
  }

  function range(pref, label, max, step, rule) {
    return '<label class="ntp-range-row"' + needs(rule) + '><span class="ntp-range-head"><span data-i18n="newtab.' + label + '"></span><span class="ntp-range-value"></span></span>' +
      '<input data-pref="' + pref + '" type="range" min="0" max="' + max + '" step="' + step + '"></label>';
  }

  function swatches(pref, values, rule) {
    return '<div class="ntp-swatches"' + needs(rule) + ">" + values.map(function (value) {
      var text = pref === "pattern" ? ' data-i18n-title="newtab.pattern' + value[0].toUpperCase() + value.slice(1) + '">' + NT.pattern(value) : ' data-grad="' + value + '" aria-label="' + (value + 1) + '">';
      return '<button type="button" class="ntp-swatch" data-pick="' + pref + '" data-value="' + value + '"' + text + "</button>";
    }).join("") + "</div>";
  }

  function ensureDrawer() {
    if (drawer) return;
    var el = make("aside", "ntp-drawer mb-pop-enter",
      '<div class="ntp-drawer-head">' +
        '<h2 class="ntp-drawer-title" data-i18n="newtab.customize"></h2>' +
        '<button id="ntp-drawer-close" class="icon-btn" type="button" data-i18n-title="chrome.close">' + ICON_CLOSE + "</button>" +
      "</div>" +
      '<div class="ntp-drawer-body">' +
        '<section class="ntp-drawer-sec">' +
          '<div class="ntp-drawer-label" id="ntp-presets-label" data-i18n="newtab.presetsLabel"></div>' +
          '<div class="ntp-presets" role="group" aria-labelledby="ntp-presets-label">' +
            NT.PRESETS.map(function (name) {
              return '<button type="button" class="preset-card" data-preset="' + name + '" data-i18n-title="newtab.preset' + name[0].toUpperCase() + name.slice(1) + 'Note">' + NT.presetCard(name) + "</button>";
            }).join("") +
          "</div>" +
        "</section>" +
        '<section class="ntp-drawer-sec" data-needs="page=own|address">' +
          segments("backgroundMode", "background", [["solid", "bgSolid"], ["gradient", "bgGradient"], ["pattern", "bgPattern"], ["image", "bgImage"]]) +
          swatches("gradientPreset", [0, 1, 2, 3], "backgroundMode=gradient") +
          swatches("pattern", NT.PATTERNS, "backgroundMode=pattern") +
          '<div class="ntp-image-actions" data-needs="backgroundMode=image">' +
            '<input id="ntp-wallpaper-file" type="file" accept="image/*" hidden>' +
            '<button id="ntp-choose-image" class="drawer-btn" type="button" data-i18n="newtab.chooseImage"></button>' +
            '<button id="ntp-clear-image" class="drawer-btn" type="button" data-needs="hasWallpaper" data-i18n="newtab.clearImage"></button>' +
          "</div>" +
          '<p class="ntp-drawer-error" id="ntp-image-error" role="alert" data-i18n="newtab.pictureFailed" hidden></p>' +
          range("imageDim", "imageDim", 85, 5, "backgroundMode=image hasWallpaper") +
          range("imageBlur", "imageBlur", 40, 2, "backgroundMode=image hasWallpaper") +
          segments("imageFit", "imageFit", [["cover", "fitCover"], ["contain", "fitContain"]], "backgroundMode=image hasWallpaper") +
          range("imagePosition", "imagePosition", 100, 5, "backgroundMode=image hasWallpaper imageFit=cover") +
        "</section>" +
        '<section class="ntp-drawer-sec" data-needs="page=own|address">' +
          toggle("showClock", "showClock") +
          toggle("clock24h", "clock24h", "showClock") +
          toggle("clockSeconds", "clockSeconds", "showClock") +
          toggle("showDate", "showDate", "showClock") +
          toggle("showGreeting", "showGreeting") +
          '<input data-pref="greetingText" data-needs="showGreeting" class="drawer-field" type="text" maxlength="60" data-i18n-placeholder="newtab.greetingPlaceholder">' +
          toggle("showSearch", "showSearch") +
          toggle("showLinks", "showLinks") +
          toggle("showSummary", "showSummary") +
          toggle("showNotes", "showNotes") +
        "</section>" +
        '<section class="ntp-drawer-sec" data-needs="page=own|address showLinks">' +
          segments("linksColumns", "linksColumns", [4, 5, 6, 8]) +
          segments("linksSize", "linksSize", [["compact", "sizeCompact"], ["medium", "sizeMedium"], ["large", "sizeLarge"]]) +
          segments("linksShape", "linksShape", [["rounded", "shapeRounded"], ["square", "shapeSquare"], ["circle", "shapeCircle"]]) +
        "</section>" +
        toggle("hideCustomizeTrigger", "customizeTriggerHide", "", "customizeTriggerHideHint") +
      "</div>" +
      '<div class="ntp-drawer-foot"><button id="ntp-open-settings" class="drawer-btn" type="button" data-i18n="newtab.moreSettings"></button></div>');
    el.id = "ntp-drawer";
    el.hidden = true;
    ntpEl.appendChild(el);
    MB.initRanges(el);
    drawer = { el: el, error: el.querySelector("#ntp-image-error"), file: el.querySelector("#ntp-wallpaper-file") };

    el.querySelector("#ntp-drawer-close").addEventListener("click", closeDrawer);
    el.querySelector("#ntp-choose-image").addEventListener("click", function () { drawer.file.click(); });
    el.querySelector("#ntp-clear-image").addEventListener("click", function () { MB.send({ cmd: "clearNewTabWallpaper" }); });
    el.querySelector("#ntp-open-settings").addEventListener("click", function () {
      closeDrawer();
      MB.send({ cmd: "openSettings" });
    });

    drawer.file.addEventListener("change", function () {
      var file = drawer.file.files && drawer.file.files[0];
      drawer.file.value = "";
      if (!file) return;
      drawer.error.hidden = true;
      NT.picture(file).then(function (url) {
        MB.send({ cmd: "setNewTabWallpaper", dataUrl: url });
      }, function () { drawer.error.hidden = false; });
    });

    el.addEventListener("click", function (e) {
      var preset = e.target.closest("[data-preset]");
      var pick = e.target.closest("[data-pick]");
      if (preset) savePrefs(NT.start(prefs, preset.dataset.preset));
      if (pick) savePrefs(patch(pick.dataset.pick, pick.dataset.value));
    });
    el.addEventListener("change", function (e) {
      var pref = e.target.dataset.pref;
      if (pref && e.target.type !== "range" && e.target.type !== "text") {
        savePrefs(patch(pref, e.target.type === "checkbox" ? e.target.checked : e.target.value));
      }
    });
    el.addEventListener("input", function (e) {
      var pref = e.target.dataset.pref;
      if (pref && (e.target.type === "range" || e.target.type === "text")) savePrefs(patch(pref, e.target.value), true);
    });
  }

  function patch(pref, value) {
    var out = {};
    out[pref] = typeof prefs[pref] === "number" ? Number(value) : value;
    return out;
  }

  function meets(rules) {
    return rules.split(" ").every(function (rule) {
      var at = rule.indexOf("=");
      return at < 0 ? !!prefs[rule] : rule.slice(at + 1).split("|").indexOf(String(prefs[rule.slice(0, at)])) !== -1;
    });
  }

  function syncDrawer() {
    if (!drawer || drawer.el.hidden) return;
    var press = function (btn, on) {
      btn.classList.toggle(btn.dataset.preset ? "selected" : "active", on);
      btn.setAttribute("aria-pressed", String(on));
    };
    drawer.el.querySelectorAll("[data-needs]").forEach(function (row) { row.hidden = !meets(row.dataset.needs); });
    drawer.el.querySelectorAll("[data-preset]").forEach(function (btn) { press(btn, NT.follows(prefs, btn.dataset.preset)); });
    drawer.el.querySelectorAll("[data-pick]").forEach(function (btn) {
      press(btn, String(prefs[btn.dataset.pick]) === btn.dataset.value);
    });
    drawer.el.querySelectorAll("[data-pref]").forEach(function (input) {
      var value = prefs[input.dataset.pref];
      if (input.type === "radio") input.checked = input.value === String(value);
      else if (input.type === "checkbox") input.checked = !!value;
      else if (input !== document.activeElement || input.type === "range") input.value = value;
      if (input.type !== "range") return;
      MB.syncRange(input);
      input.parentNode.querySelector(".ntp-range-value").textContent = MB.percent(input.dataset.pref === "imageBlur" ? Math.round(value * 2.5) : value);
    });
  }

  function openDrawer() {
    if (drawer && !drawer.el.hidden) return;
    ensureDrawer();
    drawer.error.hidden = true;
    // Leaving display:none restarts the entrance animation.
    drawer.el.hidden = false;
    syncDrawer();
  }

  function closeDrawer() {
    if (drawer) drawer.el.hidden = true;
  }

  // The open drawer covers this button and has its own close button.
  $("ntp-customize-btn").addEventListener("click", openDrawer);

  ntpEl.addEventListener("contextmenu", function (e) {
    if (e.target.closest("input, textarea, select, .link, #ntp-drawer, #link-form, #ntp-corner-zone")) return;
    e.preventDefault();
    e.stopPropagation();
    MB.send({ cmd: "newTabContextMenu", x: e.clientX, y: e.clientY });
  });

  document.addEventListener("mousedown", function (e) {
    if (drawer && !drawer.el.hidden && !drawer.el.contains(e.target)) closeDrawer();
  });

  window.addEventListener("keydown", function (e) {
    if (shown && !searchEl.hidden && !innerEl.hidden) {
      var mod = MB.isMac ? e.metaKey : e.ctrlKey;
      if (mod && !e.altKey && !e.shiftKey && ((e.key && e.key.toLowerCase() === "k") || e.code === "KeyK")) {
        e.preventDefault();
        e.stopPropagation();
        queryEl.focus();
        queryEl.select();
        return;
      }
    }
    if (e.key !== "Escape") return;
    if (drawer && !drawer.el.hidden) closeDrawer();
    else if (form && !form.el.hidden && form.el.contains(e.target)) closeForm();
    else return;
    e.preventDefault();
    e.stopPropagation();
  });

  // ------------------------------------------------------------------
  // What the top bar and Rust call
  // ------------------------------------------------------------------

  function leave() {
    searchTab = null;
    listAsked = false;
    forgetSuggestions();
    if (!shown) return;
    flushNotesSave();
    if (saveTimer !== null) sendPrefs();
    ntpEl.hidden = true;
    delete document.documentElement.dataset.ntp;
    shown = false;
    linksStale = linksStale || editing;
    editing = false;
    lastInfo = null;
    lastPrivate = null;
    summary = null;
    // The picture takes four bytes for each of its pixels.
    backdrop = "";
    bgEl.replaceChildren();
    syncClock();
    closeForm();
    closeDrawer();
  }

  window.mbNtp = {
    // `searchDraft`: what was typed in the search box of tab `tabId` before leaving it. `mayInline`:
    // addresses are completed while they are typed.
    render: function (info, tabId, searchDraft, mayInline) {
      if (!info) {
        leave();
        return;
      }
      var isPrivate = !!info.isPrivate;
      var modeChanged = lastPrivate !== isPrivate;
      lastInfo = info;
      lastPrivate = isPrivate;
      completes = mayInline;
      // What the person is still changing is newer.
      if (saveTimer === null) prefs = Object.assign({}, DEFAULT_PREFS, info.prefs);
      if (!shown) {
        shown = true;
        ntpEl.hidden = false;
        document.documentElement.dataset.ntp = "";
      }
      if (tabId !== searchTab) {
        searchTab = tabId;
        summary = null;
        listAsked = false;
        setSearch(searchDraft || "");
      }
      if (modeChanged) {
        showPrivate(isPrivate);
        if (isPrivate) closeDrawer();
      }
      if (!isPrivate) {
        lastNotes = typeof info.notes === "string" ? info.notes : "";
        if (notes && !notesDirty && document.activeElement !== notes.input && notes.input.value !== lastNotes) {
          notes.input.value = lastNotes;
        }
      }
      syncEngines(info.engines || []);
      applyPrefs();
      if (!isPrivate) {
        var next = Array.isArray(info.quickLinks) ? info.quickLinks.slice() : [];
        if (linksStale || !sameLinks(next, links)) {
          links = next;
          followLink();
          renderLinks();
        }
        syncDrawer();
      }
    },
    showSummary: function (blocked, memorySavedBytes) {
      if (!shown || !summaryEl || !summary) return;
      summary = [blocked, memorySavedBytes];
      writeSummary();
      showSummaryLine(!lastPrivate && !!prefs.showSummary);
    },
    focusSearch: function () {
      if (searchEl.hidden || innerEl.hidden) return;
      queryEl.focus();
      queryEl.setSelectionRange(queryEl.value.length, queryEl.value.length);
    },
    dropSearch: function () { setSearch(""); },
    // The answer for the text `asked`. False when it isn't for the search box.
    setSuggestions: function (items, found, asked) {
      if (!shown || document.activeElement !== queryEl) return false;
      if (asked !== undefined && asked !== typed) return true; // the next answer is on its way
      if (selected > 0) showTyped();
      suggestions = Array.isArray(items) ? items : [];
      selected = suggestions.length ? 0 : -1;
      completion = found && mayComplete ? found : null;
      if (ghost && completion && completion.text === ghost.text) {
        ghost.url = completion.url;
        return true;
      }
      if (ghost) showTyped();
      showGhost();
      return true;
    },
    suggestionsClosed: function () {
      if (selected > 0) { // what the box shows is what Enter opens
        typed = queryEl.value;
        saveSearch();
      }
      suggestions = [];
      selected = -1;
    },
    openCustomize: function () {
      if (shown && !lastPrivate) openDrawer();
    },
    refreshLocale: function () {
      syncBrand();
      enginesKey = "";
      linksStale = true;
      if (summary && summary.length) writeSummary();
      syncClock();
    },
  };
})();
