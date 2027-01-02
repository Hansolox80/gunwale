// Settings page.
//
// Every section is an inert <template> in settings.html, mounted the first time
// it opens. Each has a factory in SECTIONS that wires its controls and returns
// { render, show }: render() paints the current state, show() runs on each visit.
// Controls bound to a config path save on change; Rust validates and echoes the
// canonical state back.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  // Last state from Rust.
  var config = null;
  var state = {
    stats: null,
    isPrivate: false,
    powerStatus: { hasBattery: false, onBattery: false, batteryPercent: null },
    energySaverActive: false,
    availableEnergyModes: ["off", "always"],
    autostartEnabled: false,
    autostartBlocked: false,
    adblockLists: { inUse: [], missing: [], rules: 0 },
    wallpaperUrl: null,
    latestImportBatch: null,
    restartRequired: [],
    systemDark: true,
    defaultDownloadFolder: "",
    shortcuts: {},
  };
  var update = { stage: "idle" }; // the last "updateStatus" from Rust
  var updateWait = MB.steady();

  var SECTIONS = {};
  var mounted = {};
  var activeSection = null;
  var handlers = {};
  var content = $("content");

  // ------------------------------------------------------------------
  // Helpers
  // ------------------------------------------------------------------

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text != null) node.textContent = text;
    return node;
  }

  // An element whose text follows the language. A "key" without a dot is literal.
  function label(tag, className, key) {
    var node = el(tag, className);
    if (key.indexOf(".") === -1) node.textContent = key;
    else node.setAttribute("data-i18n", key);
    return node;
  }

  function button(className, text, onClick) {
    var b = el("button", className, text);
    b.type = "button";
    b.addEventListener("click", onClick);
    return b;
  }

  var ICONS = {
    show: ["M1.8 8S4 3.8 8 3.8 14.2 8 14.2 8 12 12.2 8 12.2 1.8 8 1.8 8Z", "M8 6.2a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6Z"],
    hide: ["M1.8 8S4 3.8 8 3.8 14.2 8 14.2 8 12 12.2 8 12.2 1.8 8 1.8 8Z", "M3 13 13 3"],
    copy: ["M6.5 5.5h6v8h-6Z", "M9.5 5.5v-3h-6v8h3"],
    edit: ["m10.6 3.2 2.2 2.2-7 7H3.6v-2.2Z"],
    restore: ["M3.5 6.2A5 5 0 1 1 3 8.6M3.2 3v3.4h3.4"],
    remove: ["M3 4.5h10M6 4.5V3.2a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.3M4.5 4.5l.6 8.3a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8.3"],
    info: ["M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11Z", "M8 7.3v3.5M8 5.2v.01"],
    puzzle: ["M3 5.4h2.9a1.7 1.7 0 1 1 3.2 0H12v2.9a1.7 1.7 0 1 1 0 3.2v2H3v-2.3a1.5 1.5 0 1 0 0-3Z"],
    pin: ["M5.5 2.8h5l-.8 3.7 1.8 1.8v1.2h-7V8.3l1.8-1.8Z", "M8 9.5v4.2"],
    search: ["M7 2.75a4.25 4.25 0 1 0 0 8.5 4.25 4.25 0 0 0 0-8.5Z", "m10.2 10.2 3.3 3.3"],
  };

  function icon(name) {
    var ns = "http://www.w3.org/2000/svg";
    var svg = document.createElementNS(ns, "svg");
    svg.setAttribute("class", "icon");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    ICONS[name].forEach(function (d) {
      var path = document.createElementNS(ns, "path");
      path.setAttribute("d", d);
      svg.appendChild(path);
    });
    return svg;
  }

  function iconButton(name, titleKey, onClick) {
    var b = button("row-action", null, MB.single(onClick));
    b.title = MB.t(titleKey);
    b.setAttribute("aria-label", b.title);
    b.appendChild(icon(name));
    return b;
  }

  function setText(node, text) {
    if (node.textContent !== text) node.textContent = text;
  }

  // One line of status text: hidden when empty, coloured by `tone`.
  function setStatus(node, text, tone) {
    node.hidden = !text;
    setText(node, text || "");
    node.classList.toggle("error", tone === "error");
    node.classList.toggle("ok", tone === "ok");
  }

  // A check that the person asked for: it says at once that it runs, and long enough to be read.
  function settle(wait, checking, show) {
    if (checking) wait.wait(show, 0);
    else wait.done(show);
  }

  function getPath(obj, path) {
    return path.split(".").reduce(function (o, k) { return o == null ? undefined : o[k]; }, obj);
  }

  function setPath(obj, path, value) {
    var keys = path.split(".");
    var last = keys.pop();
    keys.reduce(function (o, k) { return o[k]; }, obj)[last] = value;
  }

  function clamp(value, min, max) {
    return Math.max(min, Math.min(max, Number(value) || 0));
  }

  function isHexColor(s) {
    return typeof s === "string" && /^#[0-9a-f]{6}$/i.test(s);
  }

  function setInvalid(input, on) {
    input.classList.toggle("invalid", on);
    if (on) input.setAttribute("aria-invalid", "true");
    else input.removeAttribute("aria-invalid");
  }

  function onEnter(input, run) {
    input.addEventListener("keydown", function (e) {
      if (e.key === "Enter") {
        e.preventDefault();
        run();
      }
    });
  }

  function onClick(id, run) {
    $(id).addEventListener("click", run);
  }

  function pickFile(buttonId, inputId, onFile) {
    var input = $(inputId);
    onClick(buttonId, function () { input.click(); });
    input.addEventListener("change", function () {
      var file = input.files && input.files[0];
      input.value = "";
      if (file) onFile(file);
    });
  }


  var toastTimer = null;
  function toast(text) {
    var node = $("toast");
    node.textContent = text;
    node.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { node.classList.remove("show"); }, 1800);
  }

  var saver = MB.saver();
  var saveTimer = null;
  var saidLater = false; // the texts of the language just picked are still on their way
  function save(delay) {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () {
      saveTimer = null;
      saidLater = config.language !== MB.meta.language;
      saver.send(config);
      if (!saidLater) toast(MB.t("settings.saved"));
    }, delay || 0);
  }

  function rerender(id) {
    if (!config || activeSection !== id || !mounted[id]) return;
    mounted[id].render();
    lockPrivate($(id));
  }

  // A private window can't change what belongs to the normal profile (`data-private="no"`): Rust
  // refuses it, and here it is off, with the reason above it. A row keeps its text and says it there,
  // and a single button in its tooltip.
  function lockPrivate(section) {
    if (!state.isPrivate) return;
    var scope = $("private-scope");
    scope.hidden = false;
    section.querySelector("header").after(scope);
    section.querySelectorAll('[data-private="no"]').forEach(function (node) {
      var reason = node.dataset.privateNote || "settings.privacy.privateNotice";
      var row = node.classList.contains("setting");
      if (node.tagName === "BUTTON") {
        node.disabled = true;
        node.dataset.i18nTitle = reason;
        node.title = MB.t(reason);
        return;
      }
      if (row) node.querySelectorAll("button, input, select").forEach(function (c) { c.disabled = true; });
      else node.inert = true;
      node.classList.add(row ? "disabled" : "locked");
      if ("told" in node.dataset) return; // once, however often the section is drawn
      node.dataset.told = "";
      var note = label(row ? "div" : "p", row ? "hint" : "private-note", reason);
      note.textContent = MB.t(reason);
      if (row) node.querySelector(".text").appendChild(note);
      else node.before(note);
    });
  }

  // ------------------------------------------------------------------
  // Appearance preview: apply a choice before Rust echoes it
  // ------------------------------------------------------------------

  function resolvedTheme(a) {
    // The program knows the mode of the system: pages are told what the person chose for sites.
    var light = a.colorMode === "light" || (a.colorMode === "system" && state.systemDark === false);
    return light ? a.lightTheme : a.theme;
  }

  function applyLocalAppearance() {
    MB.applyAppearance(Object.assign({}, config.appearance, {
      resolvedTheme: resolvedTheme(config.appearance),
      energySaverActive: state.energySaverActive,
    }));
  }

  // ------------------------------------------------------------------
  // Markup shorthand (documented at the top of settings.html)
  // ------------------------------------------------------------------

  var labelCount = 0;

  function eachOption(list, visit) {
    list.split(" ").forEach(function (pair) {
      var at = pair.indexOf("=");
      visit(pair.slice(0, at), pair.slice(at + 1));
    });
  }

  function radio(name, value) {
    var input = el("input");
    input.type = "radio";
    input.name = name;
    input.value = value;
    return input;
  }

  function choiceRow(name, value, labelKey, hintKey) {
    var row = el("label", "choice");
    var text = el("span", "text");
    text.appendChild(label("span", "label", labelKey));
    if (hintKey) text.appendChild(label("span", "hint", hintKey));
    row.appendChild(radio(name, value));
    row.appendChild(text);
    return row;
  }

  function expandRow(row) {
    var data = row.dataset;
    if (data.choice) {
      eachOption(data.choice, function (name, value) {
        var choice = choiceRow(name, value, data.label, data.hint);
        choice.dataset.label = data.label; // the search finds it by this
        if (data.hint) choice.dataset.hint = data.hint;
        row.replaceWith(choice);
      });
      return;
    }

    var text = el("div", "text");
    var title = label("div", "label", data.label);
    title.id = "setting-label-" + (++labelCount);
    text.appendChild(title);
    if (data.hint) text.appendChild(label("div", "hint", data.hint));
    row.querySelectorAll(":scope > .hint").forEach(function (hint) { text.appendChild(hint); });
    row.insertBefore(text, row.firstChild);

    var control = null;
    if (data.switch) {
      control = el("input", "switch");
      control.type = "checkbox";
      control.dataset.bind = data.switch;
    } else if (data.segmented) {
      control = el("div", "segmented");
      control.setAttribute("role", "radiogroup");
      eachOption(data.options, function (value, key) {
        var option = el("label");
        var input = radio(data.segmented, value);
        if ("number" in data) input.dataset.number = "";
        option.appendChild(input);
        option.appendChild(label("span", "", key));
        control.appendChild(option);
      });
    } else if (data.select) {
      control = el("select", "field");
      control.dataset.bind = data.select;
      if ("number" in data) control.dataset.number = "";
      eachOption(data.options, function (value, key) {
        var option = label("option", "", key);
        option.value = value;
        control.appendChild(option);
      });
    }
    if (control) row.appendChild(control);
    if (row.tagName !== "LABEL") {
      var target = row.querySelector("select, textarea, .segmented, .theme-grid, .swatches, .field, input[type=range], input[type=color]");
      if (target) target.setAttribute("aria-labelledby", title.id);
    }
  }

  function expand(root) {
    root.querySelectorAll("[data-label]").forEach(expandRow);
    root.querySelectorAll("[data-title]").forEach(function (group) {
      var head = el("div", "group-head");
      head.appendChild(label("h3", "group-title", group.dataset.title));
      if (group.dataset.note) head.appendChild(label("p", "group-note", group.dataset.note));
      group.insertBefore(head, group.firstChild);
    });
    root.querySelectorAll("a[data-page]").forEach(function (a) {
      a.href = (MB.meta.pages && MB.meta.pages[a.dataset.page]) || "#";
    });
  }

  // ------------------------------------------------------------------
  // Bound controls: one listener, one painter
  // ------------------------------------------------------------------

  // Radios outside the config (the import wizard) use an "imp-" name.
  function configPath(input) {
    if (input.dataset.bind) return input.dataset.bind;
    return input.type === "radio" && input.name.indexOf("imp-") !== 0 ? input.name : "";
  }

  function renderControls(section) {
    section.querySelectorAll("[data-bind]").forEach(function (input) {
      var value = getPath(config, input.dataset.bind);
      if (input.type === "checkbox") input.checked = !!value;
      else if (value != null) input.value = String(value);
    });
    section.querySelectorAll('input[type="radio"]').forEach(function (input) {
      var path = configPath(input);
      if (path) input.checked = String(getPath(config, path)) === input.value;
    });
    section.querySelectorAll("[data-restart]").forEach(function (hint) {
      hint.hidden = state.restartRequired.indexOf(hint.dataset.restart) === -1;
    });
    renderDependencies(section);
  }

  // "path" is a switch that must be on, "path=a|b" a choice that must be one of these. All of them.
  function meets(requires) {
    return requires.split(" ").every(function (rule) {
      var at = rule.indexOf("=");
      if (at === -1) return !!getPath(config, rule);
      return rule.slice(at + 1).split("|").indexOf(String(getPath(config, rule.slice(0, at)))) !== -1;
    });
  }

  // Rows that only matter while something else is chosen. A group that has nothing to do with the
  // choice goes away.
  function renderDependencies(section) {
    section.querySelectorAll("[data-shown-for]").forEach(function (part) { part.hidden = !meets(part.dataset.shownFor); });
    section.querySelectorAll("[data-requires]").forEach(function (row) {
      // A row in a group that is off is off too.
      var on = meets(row.dataset.requires) && !row.parentElement.closest("[data-requires].disabled");
      row.classList.toggle("disabled", !on);
      row.querySelectorAll("input, select").forEach(function (c) { c.disabled = !on; });
    });
  }

  // Extra work after a path changes. Return false to skip the default save.
  var AFTER_CHANGE = {
    "appearance.toolbarButtons.home": function (on) { config.appearance.showHomeButton = on; },
    "appearance.toolbarButtons.sleepIndicator": function (on) { config.appearance.showMemoryIndicator = on; },
    "newTab.page": function (page) {
      if (page !== "address" || config.newTab.customUrl) return true;
      // Nothing to open yet: saved once there is an address.
      rerender("newtab");
      $("nt-address").focus();
      return false;
    },
    "appearance.bookmarksBarMode": function (mode) { config.appearance.showBookmarksBar = mode === "always"; },
    "adblock.enabled": function (on) {
      config.privacy.adBlocker = on;
      syncPrivacyProfile();
    },
  };

  content.addEventListener("change", function (e) {
    var input = e.target;
    var path = config && configPath(input);
    if (!path) return;
    var value = input.type === "checkbox" ? input.checked : input.value;
    if ("number" in input.dataset) value = Number(value);

    var after = AFTER_CHANGE[path];
    if (path !== "startupBehavior") setPath(config, path, value);
    if (after && after(value) === false) return;
    if (path.indexOf("privacy.") === 0 && path !== "privacy.profile") syncPrivacyProfile();
    if (path.indexOf("appearance.") === 0) applyLocalAppearance();
    if (path.indexOf("newTab.") === 0) rerender("newtab");
    renderDependencies($(activeSection));
    save();
  });

  // The name of a setting, as its row says it. The rows of a section that was not opened yet are in
  // its template.
  function nameOf(path) {
    var label = {
      "adblock.tier": "settings.adblock.listsGroup",
      "autofill.clipboardClearSecs": "settings.autofill.clipboardClear",
      "performance.preload.mode": "settings.performance.preloadGroup",
      "updates.channel": "settings.about.updateChannel",
      timeMachine: "timeMachine.title",
    }[path];
    if (label) return MB.t(label);
    var found = null;
    [document].concat(Array.prototype.map.call(document.querySelectorAll(".section template"), function (t) { return t.content; }))
      .some(function (root) { return (found = root.querySelector('[data-switch="' + path + '"]')); });
    return found ? MB.t(found.dataset.label) : path;
  }

  // A file with settings changes nothing until the person has seen what it would do.
  handlers.importPreview = function (msg) {
    function text(key) { return MB.t("settings.importPreview." + key); }
    var sum = document.createDocumentFragment();

    var counts = el("dl");
    [["look", msg.look], ["use", msg.use], ["safety", msg.safety]].forEach(function (row) {
      var line = el("div");
      line.append(el("dt", "", text(row[0])), el("dd", "", row[1] ? MB.plural("settings.importPreview.changes", row[1]) : text("noChanges")));
      counts.appendChild(line);
    });
    sum.append(el("h4", "", text("counts")), counts);

    if (msg.notes.length || msg.weaker.length) {
      var notes = el("dl");
      msg.notes.forEach(function (note) {
        var line = el("div");
        var values = el("dd");
        var none = text(note.what === "downloads" ? "systemFolder" : "none");
        values.append(el("s", "", note.from || none), " ", el("span", "", note.to || none));
        line.append(el("dt", "", text(note.what)), values);
        notes.appendChild(line);
      });
      if (msg.weaker.length) {
        var off = el("div");
        off.append(el("dt", "", text("weaker")), el("dd", "", msg.weaker.map(nameOf).join(", ")));
        notes.appendChild(off);
      }
      sum.append(el("h4", "", text("attention")), notes);
    }

    if (msg.scripts.length) {
      var list = el("ul");
      msg.scripts.forEach(function (rule) {
        var kinds = [rule.js && "JavaScript", rule.css && "CSS", rule.here && text("here")].filter(Boolean).join(", ");
        var line = el("li", "", (rule.name || rule.pattern) + (kinds ? " (" + kinds + ")" : ""));
        line.appendChild(el("code", "", rule.pattern));
        list.appendChild(line);
      });
      sum.append(el("h4", "", text("scripts")), el("p", "import-warning", text("scriptsWarning")), list);
    }

    function answer(accept) { MB.send({ cmd: "answerImport", number: msg.number, accept: accept }); }
    MB.confirm({
      title: text(msg.whole ? "title" : "titleLook"),
      desc: text("text"),
      extra: sum,
      confirmLabel: MB.t("settings.migration.importJson"),
      safe: true,
      onConfirm: function () { answer(true); },
      onCancel: function () { answer(false); },
    });
  };

  // ------------------------------------------------------------------
  // Uninstall
  // ------------------------------------------------------------------

  var uninstall = null; // the dialog: { set(message, isError), busy }

  function openUninstallDialog() {
    function tick(key) {
      var input = el("input", "check"), row = el("label", "check-row");
      input.type = "checkbox";
      row.append(input, el("span", "", MB.t(key)));
      input.addEventListener("change", function () { set(""); });
      return { input: input, row: row };
    }
    var erase = tick("uninstall.deleteDataLabel"), sure = tick("uninstall.confirmSecondStep");
    var danger = el("div", "danger-part"), warning = el("p", "", MB.t("uninstall.deleteDataWarning"));
    warning.setAttribute("role", "alert");
    danger.append(warning, sure.row);
    var status = el("p", "note");
    status.setAttribute("role", "status");
    var me = { busy: false, set: set };

    function set(message, isError) {
      if (!erase.input.checked) sure.input.checked = false;
      danger.hidden = !erase.input.checked;
      setStatus(status, message, isError ? "error" : "");
      erase.input.disabled = sure.input.disabled = dialog.buttons[0].disabled = me.busy;
      dialog.buttons[1].disabled = me.busy || (erase.input.checked && !sure.input.checked);
    }
    var dialog = MB.dialog({
      title: MB.t("uninstall.title"),
      content: [MB.t("uninstall.body"), erase.row, el("p", "note under-check", MB.t("uninstall.deleteDataDesc")), danger, status],
      stays: function () { return me.busy; },
      no: function () { uninstall = null; },
      answers: [
        { label: MB.t("uninstall.cancel") },
        {
          label: MB.t("uninstall.confirm"), kind: "confirm", stays: true,
          run: function () {
            me.busy = true;
            set(MB.t("uninstall.starting"));
            MB.send({ cmd: "uninstallApp", deleteData: erase.input.checked });
          },
        },
      ],
    });
    set("");
    uninstall = me;
  }

  handlers.uninstallResult = function (msg) {
    if (msg.ok || !uninstall || !uninstall.busy) return;
    var key = msg.private ? "settings.privacy.privateNotice" : msg.errorKey;
    var text = key ? MB.t(key) : MB.t("uninstall.error", { error: msg.error || "" });
    uninstall.busy = false;
    uninstall.set(text, true);
  };

  // ------------------------------------------------------------------
  // Tabs (Autofill & vault, Import & export)
  // ------------------------------------------------------------------

  function bindTabs(tablist, select) {
    var tabs = Array.prototype.slice.call(tablist.children);
    function activate(tab) {
      tabs.forEach(function (t) {
        t.setAttribute("aria-selected", t === tab ? "true" : "false");
        t.tabIndex = t === tab ? 0 : -1;
      });
      select(tab.dataset.tab);
    }
    tablist.addEventListener("click", function (e) {
      var tab = e.target.closest(".tab");
      if (tab) activate(tab);
    });
    tablist.addEventListener("keydown", function (e) {
      var step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
      if (!step) return;
      var shown = tabs.filter(function (t) { return !t.hidden; });
      var next = shown[(shown.indexOf(document.activeElement) + step + shown.length) % shown.length];
      next.focus();
      activate(next);
    });
    activate(tabs[0]);
  }

  // ------------------------------------------------------------------
  // Language (Appearance and About show the same choice)
  // ------------------------------------------------------------------

  function bindLanguage(select) {
    select.addEventListener("change", function () {
      if (!config) return;
      config.language = select.value;
      save();
    });
    return function () {
      var languages = MB.meta.languages || [{ code: MB.meta.language || "en", name: MB.meta.languageName || "English" }];
      if (select.options.length !== languages.length) {
        select.textContent = "";
        languages.forEach(function (lang) {
          var option = el("option", "", lang.name);
          option.value = lang.code;
          select.appendChild(option);
        });
      }
      select.value = config.language || MB.meta.language;
      if (select.selectedIndex === -1) select.selectedIndex = 0;
    };
  }

  // A slider bound to a config path, with its value shown next to it.
  // `say` makes the text next to the slider from its value.
  function bindRange(id, path, say, afterInput) {
    var input = $(id);
    var output = $(id + "-val");
    input.addEventListener("input", function () {
      output.textContent = say(Number(input.value));
      if (!config) return;
      setPath(config, path, Number(input.value));
      if (afterInput) afterInput();
      save(250);
    });
    return function () {
      input.value = String(getPath(config, path));
      output.textContent = say(Number(input.value));
      MB.syncRange(input);
    };
  }

  // ------------------------------------------------------------------
  // 1. Appearance
  // ------------------------------------------------------------------

  var DEFAULT_CUSTOM_THEME = {
    baseColor: "#0f1117",
    surfaceColor: "#181c26",
    accentColor: "#5e8bff",
    borderIntensity: "subtle",
    contrast: "normal",
  };
  var MAX_SAVED_THEMES = 30;

  SECTIONS.appearance = function () {
    var renderLanguage = bindLanguage($("language-select"));
    var renderZoom = bindRange("default-zoom", "defaultZoom", MB.percent);
    var renderMinSize = bindRange("web-font-min-size", "appearance.webFonts.minSize", function (v) { return v + " px"; });

    // The websites that keep their own colours. They are added from the menu of a page.
    function renderLightSites() {
      var list = $("light-sites");
      list.textContent = "";
      config.darkSites.except.forEach(function (host) {
        var row = el("li");
        row.appendChild(el("span", "", host));
        row.appendChild(button("btn ghost", MB.t("settings.appearance.darkenAgain"), function () {
          config.darkSites.except = config.darkSites.except.filter(function (h) { return h !== host; });
          renderLightSites();
          save();
        }));
        list.appendChild(row);
      });
      list.hidden = !list.childNodes.length;
      var hint = $("light-sites-hint");
      hint.hidden = !list.hidden;
      setText(hint, MB.t("settings.appearance.noLightSites"));
    }

    // The whole customization in a file, and the way back to the first appearance.
    function lookStatus(text, isError) {
      setStatus($("look-status"), text, isError ? "error" : "ok");
    }
    onClick("look-export", function () { MB.send({ cmd: "exportCustomization" }); });
    handlers.customizationExported = function (msg) {
      if (msg.ok) lookStatus(MB.t("settings.migration.fileSaved", { path: msg.path || "" }));
      else lookStatus(MB.t("settings.migration.exportFailed", { error: msg.error || "" }), true);
    };
    pickFile("look-import", "look-import-file", function (file) {
      MB.readFile(file, function (text) {
        MB.send({ cmd: "previewImport", json: text, whole: false });
      }, function (error) { handlers.importFailed({ error: error }); });
    });
    handlers.customizationImported = function (msg) {
      if (!msg.ok) lookStatus(MB.t("settings.customization.none"), true);
      else if (msg.engine) lookStatus(MB.t("settings.customization.importedSearch", { engine: msg.engine }));
      else lookStatus(MB.t("settings.customization.imported"));
    };
    onClick("look-restore", function () {
      MB.confirm({
        title: MB.t("settings.customization.restoreTitle"),
        desc: MB.t("settings.customization.restoreText"),
        confirmLabel: MB.t("settings.customization.restoreConfirm"),
        onConfirm: function () {
          MB.send({ cmd: "resetAppearance" });
          lookStatus(MB.t("settings.customization.restored"));
        },
      });
    });

    // Theme cards: one list for each mode, and the person's own theme in both.
    function themeGrid(host, place, ids) {
      return ids.concat("custom").map(function (id) {
        var card = button("theme-card", null, function () {
          if (!config) return;
          config.appearance[place] = id;
          apply();
          save();
        });
        var preview = el("span", "theme-preview");
        preview.dataset.themePreview = id;
        preview.innerHTML = MB.THEME_PREVIEW;
        card.dataset.themeId = id;
        card.setAttribute("role", "radio");
        card.appendChild(preview);
        card.appendChild(label("span", "theme-name", "settings.appearance.themes." + id));
        host.appendChild(card);
        return card;
      });
    }
    var grids = {
      theme: themeGrid($("dark-themes"), "theme", MB.THEMES.dark),
      lightTheme: themeGrid($("light-themes"), "lightTheme", MB.THEMES.light),
    };

    // The icon: one picture for each style, and below it the chosen one as the system's bar shows it.
    function pictureFor(style, pixels) {
      var need = pixels * (window.devicePixelRatio || 1);
      return MB.shipPicture(style, [32, 48, 64].find(function (side) { return side >= need; }) || 256);
    }
    var icons = MB.meta.icons.map(function (style) {
      var card = button("icon-card", null, function () {
        if (!config || config.appearance.icon === style) return;
        config.appearance.icon = style;
        shortcutsSaid = "";
        apply();
        save();
      });
      var img = el("img");
      img.alt = "";
      img.width = img.height = 48;
      img.src = pictureFor(style, 48);
      card.dataset.icon = style;
      card.setAttribute("role", "radio");
      card.appendChild(img);
      card.appendChild(label("span", "icon-name", "settings.appearance.icons." + style));
      $("icon-styles").appendChild(card);
      return card;
    });

    var shortcutsRow = $("icon-shortcuts-row");
    if (shortcutsRow && !MB.meta.iconShortcuts) {
      shortcutsRow.remove();
      shortcutsRow = null;
    }
    // Rust gives the shortcuts the style as soon as it is chosen, and says here what became of them.
    var shortcutsSaid = "";
    var shortcutsAsked = false;
    var shortcutsWait = MB.steady();
    if (shortcutsRow) {
      var tell = function (text) {
        shortcutsSaid = text;
        if (config) renderIcon();
      };
      handlers.shortcutIcons = function (msg) {
        if (msg.working) {
          return shortcutsWait.wait(function () { tell(MB.t("settings.appearance.iconApplying")); });
        }
        var done = msg.done;
        var parts = [];
        if (done && done.changed) parts.push(MB.t("settings.appearance.iconChanged", { count: done.changed }));
        if (done && done.refused) parts.push(MB.t("settings.appearance.iconRefused", { count: done.refused }));
        if (!parts.length) parts.push(MB.t(done ? "settings.appearance.iconNone" : "settings.appearance.iconFailed"));
        // Windows keeps the picture of the button of a window that isn't pinned until the program starts again.
        if (done && done.changed && MB.meta.platform === "windows") parts.push(MB.t("settings.appearance.iconReopen"));
        shortcutsWait.done(function () { tell(parts.join(" ")); });
      };
    }

    function renderIcon() {
      icons.forEach(function (card) {
        var on = card.dataset.icon === config.appearance.icon;
        card.classList.toggle("selected", on);
        card.setAttribute("aria-checked", on ? "true" : "false");
      });
      // The pictures of the taskbar are the ones of 32 px shown at 24, as the system does it.
      var bar = pictureFor(config.appearance.icon, 32);
      document.querySelectorAll("#icon-bar img").forEach(function (img) {
        if (img.getAttribute("src") !== bar) img.src = bar;
      });
      if (!shortcutsRow) return;
      shortcutsRow.hidden = !!state.isPrivate;
      var hint = MB.meta.platform === "windows" ? "iconShortcutsWindows" : "iconShortcutsLinux";
      $("icon-shortcuts-hint").textContent = shortcutsSaid || MB.t("settings.appearance." + hint);
      // A choice of an older version may not have reached them yet.
      if (!shortcutsAsked && !state.isPrivate) {
        shortcutsAsked = true;
        MB.send({ cmd: "setShortcutIcons" });
      }
    }

    function usesCustom() {
      return resolvedTheme(config.appearance) === "custom";
    }

    // A colour typed as text, with or without the "#".
    function bindHex(id, use) {
      var input = $(id);
      input.addEventListener("input", function () { setInvalid(input, false); });
      input.addEventListener("change", function () {
        var color = input.value.trim().toLowerCase().replace(/^#?/, "#");
        if (/^#[0-9a-f]{3}$/.test(color)) color = color.replace(/[0-9a-f]/g, "$&$&");
        setInvalid(input, !isHexColor(color));
        if (config && isHexColor(color)) use(color);
      });
    }

    // Accent
    var customAccent = $("custom-color");
    var swatches = Object.keys(MB.ACCENTS).map(function (name) {
      var swatch = button("swatch", null, function () { setAccent(MB.ACCENTS[name]); });
      swatch.dataset.color = MB.ACCENTS[name];
      swatch.style.setProperty("--c", MB.ACCENTS[name]);
      swatch.setAttribute("data-i18n-title", "settings.appearance.accents." + name);
      $("swatches").insertBefore(swatch, $("custom-color-wrap"));
      return swatch;
    });

    function setAccent(color, delay) {
      if (!config) return;
      config.appearance.accentColor = color;
      if (usesCustom()) config.appearance.customTheme.accentColor = color;
      else config.appearance.accentFromTheme = false;
      apply();
      save(delay);
    }
    customAccent.addEventListener("input", function () { setAccent(customAccent.value.toLowerCase(), 250); });
    bindHex("custom-color-hex", setAccent);

    // The person's own theme
    var colors = [
      { key: "baseColor", input: $("ct-base"), preview: "--tp-bg" },
      { key: "surfaceColor", input: $("ct-surface"), preview: "--tp-omni" },
      { key: "accentColor", input: $("ct-accent"), preview: "--tp-accent" },
    ];
    colors.forEach(function (c) {
      function use(color, delay) {
        if (!config) return;
        config.appearance.customTheme[c.key] = color;
        apply();
        save(delay);
      }
      c.input.addEventListener("input", function () { use(c.input.value.toLowerCase(), 200); });
      bindHex(c.input.id + "-hex", use);
    });

    function useCustomTheme(theme) {
      config.appearance.customTheme = Object.assign({ name: "" }, DEFAULT_CUSTOM_THEME, theme);
      apply();
      save();
    }

    // Any theme can be the start: its colours are those of its card.
    var from = $("ct-from");
    from.addEventListener("change", function () {
      var card = $("custom-theme-card-wrap").parentNode.querySelector('[data-theme-preview="' + from.value + '"]');
      from.value = "";
      if (!config || !card) return;
      var look = getComputedStyle(card);
      var theme = {};
      colors.forEach(function (c) { theme[c.key] = look.getPropertyValue(c.preview).trim().toLowerCase(); });
      useCustomTheme(theme);
    });

    onClick("ct-export", function () {
      if (!config) return;
      MB.send({ cmd: "exportTheme", theme: config.appearance.customTheme });
    });
    handlers.themeExported = function (msg) {
      toast(msg.ok
        ? MB.t("settings.migration.fileSaved", { path: msg.path || "" })
        : MB.t("settings.migration.exportFailed", { error: msg.error || "" }));
    };

    pickFile("ct-import", "ct-import-file", function (file) {
      MB.readFile(file, function (text) {
        var theme = null;
        try { theme = JSON.parse(text); } catch (_) { /* reported below */ }
        if (!theme || !colors.every(function (c) { return isHexColor(theme[c.key]); })) {
          toast(MB.t("settings.customTheme.invalidFile"));
          return;
        }
        useCustomTheme({
          name: typeof theme.name === "string" ? theme.name.trim().slice(0, 40) : "",
          baseColor: theme.baseColor.toLowerCase(),
          surfaceColor: theme.surfaceColor.toLowerCase(),
          accentColor: theme.accentColor.toLowerCase(),
          borderIntensity: ["none", "subtle", "crisp", "strong"].indexOf(theme.borderIntensity) !== -1 ? theme.borderIntensity : "subtle",
          contrast: ["low", "normal", "high"].indexOf(theme.contrast) !== -1 ? theme.contrast : "normal",
        });
      }, toast);
    });

    onClick("ct-reset", function () {
      if (config) useCustomTheme({});
    });

    // Themes kept under a name. Saving under a name that exists replaces that theme.
    var themeName = $("ct-name");
    var renaming = null;

    function savedAt(name) {
      return config.appearance.savedThemes.findIndex(function (t) { return t.name.toLowerCase() === name.toLowerCase(); });
    }

    function keepTheme() {
      if (!config) return;
      var saved = config.appearance.savedThemes;
      var name = themeName.value.trim();
      var at = savedAt(name);
      setInvalid(themeName, !name);
      if (!name) return themeName.focus();
      if (at === -1 && saved.length >= MAX_SAVED_THEMES) return toast(MB.t("settings.customTheme.tooMany", { count: MAX_SAVED_THEMES }));
      config.appearance.customTheme.name = name;
      saved.splice(at === -1 ? saved.length : at, at === -1 ? 0 : 1, Object.assign({}, config.appearance.customTheme));
      renderSaved();
      save();
    }
    onClick("ct-save", keepTheme);
    onEnter(themeName, keepTheme);
    themeName.addEventListener("input", function () { setInvalid(themeName, false); });

    function renameTheme(theme, name) {
      renaming = null;
      var at = savedAt(name);
      if (name && (at === -1 || config.appearance.savedThemes[at] === theme)) {
        if (config.appearance.customTheme.name === theme.name) config.appearance.customTheme.name = name;
        theme.name = name;
        save();
      } else if (name) {
        toast(MB.t("settings.customTheme.nameTaken"));
      }
      renderSaved();
    }

    function removeTheme(theme) {
      config.appearance.savedThemes = config.appearance.savedThemes.filter(function (t) { return t !== theme; });
      renderSaved();
      save();
    }

    function renderSaved() {
      var a = config.appearance;
      var list = $("ct-saved");
      list.textContent = "";
      list.hidden = !a.savedThemes.length;
      a.savedThemes.forEach(function (theme) {
        var row = el("div", "saved-theme");
        if (renaming === theme.name) {
          var input = el("input", "field");
          input.maxLength = 40;
          input.value = theme.name;
          onEnter(input, function () { renameTheme(theme, input.value.trim()); });
          input.addEventListener("keydown", function (e) { if (e.key === "Escape") renameTheme(theme, ""); });
          row.appendChild(input);
          row.appendChild(button("btn", MB.t("newtab.save"), function () { renameTheme(theme, input.value.trim()); }));
          list.appendChild(row);
          input.focus();
          input.select();
          return;
        }
        var use = button("saved-theme-name", null, function () { useCustomTheme(theme); });
        use.setAttribute("aria-pressed", String(a.customTheme.name === theme.name));
        colors.forEach(function (c) {
          var dot = el("i");
          dot.style.background = theme[c.key];
          use.appendChild(dot);
        });
        use.appendChild(el("span", "", theme.name));
        row.appendChild(use);
        row.appendChild(iconButton("edit", "settings.customTheme.rename", function () {
          renaming = theme.name;
          renderSaved();
        }));
        row.appendChild(iconButton("remove", "newtab.remove", function () { removeTheme(theme); }));
        list.appendChild(row);
      });
      if (document.activeElement !== themeName) themeName.value = a.customTheme.name || "";
    }

    // The accent and the kind of theme change which rows matter.
    AFTER_CHANGE["appearance.accentFromTheme"] = AFTER_CHANGE["appearance.colorMode"] = function () {
      applyLocalAppearance();
      renderTheme();
    };

    function apply() {
      applyLocalAppearance();
      renderControls($("appearance"));
      renderTheme();
      renderIcon();
    }

    function renderTheme() {
      var a = config.appearance;
      var custom = usesCustom();
      $("dark-theme-row").hidden = a.colorMode === "light";
      $("light-theme-row").hidden = a.colorMode === "dark";
      Object.keys(grids).forEach(function (place) {
        grids[place].forEach(function (card) {
          var on = card.dataset.themeId === a[place];
          card.classList.toggle("selected", on);
          card.setAttribute("aria-checked", on ? "true" : "false");
        });
      });

      var accent = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim().toLowerCase();
      var chosen = custom || !a.accentFromTheme;
      var preset = false;
      swatches.forEach(function (swatch) {
        var on = chosen && swatch.dataset.color === accent;
        preset = preset || on;
        swatch.classList.toggle("selected", on);
        swatch.setAttribute("aria-pressed", on ? "true" : "false");
      });
      $("accent-theme-row").hidden = custom;
      $("custom-color-wrap").classList.toggle("selected", chosen && !preset);
      customAccent.value = accent;
      if (document.activeElement !== $("custom-color-hex")) $("custom-color-hex").value = accent;

      $("custom-theme-card-wrap").hidden = !custom;
      $("border-row").hidden = custom; // the custom theme has its own border setting
      if (!custom) return;
      colors.forEach(function (c) {
        var value = isHexColor(a.customTheme[c.key]) ? a.customTheme[c.key].toLowerCase() : DEFAULT_CUSTOM_THEME[c.key];
        var hex = $(c.input.id + "-hex");
        c.input.value = value;
        if (document.activeElement !== hex) hex.value = value;
      });
      // MB.applyAppearance picks light or dark text from the base colour.
      var ink = document.documentElement.dataset.polarity === "light" ? "#14171f" : "#eef1f6";
      var ratio = MB.contrastRatio(colors[0].input.value, ink);
      setText($("ct-contrast"), MB.t(ratio >= 4.5 ? "settings.customTheme.contrastGood" : "settings.customTheme.contrastLow", {
        ratio: ratio.toFixed(1),
      }));
      $("ct-contrast").classList.toggle("low", ratio < 4.5);
      renderSaved();
    }

    function renderFrom() {
      if (from.dataset.language === MB.meta.language) return; // it may be open
      from.dataset.language = MB.meta.language;
      from.textContent = "";
      ["", "dark", "light"].forEach(function (kind) {
        (kind ? MB.THEMES[kind] : [""]).forEach(function (id) {
          var option = el("option", "", MB.t(id ? "settings.appearance.themes." + id : "settings.customTheme.choose"));
          option.value = id;
          from.appendChild(option);
        });
      });
    }

    return {
      render: function () {
        renderLanguage();
        renderZoom();
        renderMinSize();
        renderLightSites();
        renderFrom();
        renderTheme();
        renderIcon();
      },
    };
  };

  // ------------------------------------------------------------------
  // 2. Layout & toolbar
  // ------------------------------------------------------------------

  // In the order they have on the screen.
  var TOOLBAR_BUTTONS = {
    backForward: "btnBackForward",
    reload: "btnReload",
    home: "btnHome",
    zoom: "btnZoom",
    shield: "btnShield",
    star: "btnStar",
    sidebar: "btnSidebar",
    tabCount: "btnTabCount",
    tabSearch: "tabSearchBtn",
    bookmarks: "btnBookmarks",
    splitView: "btnSplitView",
    capture: "btnCapture",
    timeMachine: "btnTimeMachine",
    darkSites: "btnDarkSites",
    downloads: "btnDownloads",
    privateWindow: "btnPrivate",
    stats: "btnStats",
    sleepIndicator: "btnSleep",
    energyIndicator: "energyIndicatorBtn",
  };

  SECTIONS.toolbar = function () {
    Object.keys(TOOLBAR_BUTTONS).forEach(function (name) {
      var row = el("label");
      var check = el("input", "check");
      check.type = "checkbox";
      check.dataset.bind = "appearance.toolbarButtons." + name;
      row.appendChild(check);
      // Its button is not on the bar while it is off: the choice waits.
      if (name === "timeMachine") row.dataset.requires = "timeMachine.enabled";
      row.appendChild(label("span", "", "settings.appearance." + TOOLBAR_BUTTONS[name]));
      $("toolbar-buttons").appendChild(row);
    });

    var renderWidth = bindRange("sidebar-width", "appearance.sidebarWidth", function (px) { return px + " px"; });
    var home = $("home-page");
    var ownPage = MB.meta.scheme + "://newtab";
    home.addEventListener("input", function () { setInvalid(home, false); });
    home.addEventListener("change", function () {
      if (!config) return;
      var url = home.value.trim() ? normalizeStartupUrl(home.value) : ownPage;
      setInvalid(home, !url);
      if (!url || url === config.homePage) return;
      config.homePage = url;
      save();
    });
    return {
      render: function () {
        renderWidth();
        if (document.activeElement !== home) home.value = config.homePage === ownPage ? "" : config.homePage;
      },
    };
  };

  // ------------------------------------------------------------------
  // 3. New Tab page, with a miniature that mirrors every option
  // ------------------------------------------------------------------

  var LINK_ICONS = { "wikipedia.org": "wikipedia", "github.com": "github", "youtube.com": "youtube", "news.ycombinator.com": "hackernews" };

  SECTIONS.newtab = function () {
    var root = $("newtab");
    var stage = $("nt-preview-stage");
    var backdropEl = $("nt-pv-bg");
    var backdrop = "";
    var greeting = $("nt-greeting-text");
    var address = $("nt-address");
    var clockTimer = null;
    var renderedLinks = "";
    var renderRanges = [
      bindRange("nt-image-dim", "newTab.imageDim", MB.percent, renderPreview),
      bindRange("nt-image-blur", "newTab.imageBlur", function (v) { return MB.percent(Math.round(v * 2.5)); }),
      bindRange("nt-image-position", "newTab.imagePosition", MB.percent, renderPreview),
    ];

    var presets = MB.newTab.PRESETS.map(function (name) {
      var card = button("preset-card", null, function () {
        if (!config) return;
        Object.assign(config.newTab, MB.newTab.start(config.newTab, name));
        renderControls(root);
        render();
        save();
      });
      card.innerHTML = MB.newTab.presetCard(name, true);
      $("nt-presets").appendChild(card);
      return function () {
        var on = MB.newTab.follows(config.newTab, name);
        card.classList.toggle("selected", on);
        card.setAttribute("aria-pressed", String(on));
      };
    });
    MB.applyI18n($("nt-presets"));

    address.addEventListener("change", function () {
      if (!config) return;
      var url = normalizeStartupUrl(address.value);
      setInvalid(address, !url);
      if (!url) return;
      config.newTab.customUrl = url;
      render();
      save();
    });

    // One button for each background of a kind; `pref` keeps the one that is chosen.
    function choices(box, pref, values, dress) {
      return values.map(function (value) {
        var swatch = button("backdrop-swatch", null, function () {
          if (!config) return;
          config.newTab[pref] = value;
          render();
          save();
        });
        swatch.setAttribute("role", "radio");
        dress(swatch, value);
        box.appendChild(swatch);
        return function () {
          var on = config.newTab[pref] === value;
          swatch.classList.toggle("selected", on);
          swatch.setAttribute("aria-checked", String(on));
        };
      });
    }
    var renderChoices = choices($("nt-gradients"), "gradientPreset", [0, 1, 2, 3], function (swatch, n) {
      swatch.dataset.grad = String(n);
      swatch.setAttribute("aria-label", String(n + 1));
    }).concat(choices($("nt-patterns"), "pattern", MB.newTab.PATTERNS, function (swatch, name) {
      swatch.innerHTML = MB.newTab.pattern(name);
      swatch.setAttribute("data-i18n-title", "newtab.pattern" + name[0].toUpperCase() + name.slice(1));
    }));
    MB.applyI18n($("nt-patterns"));

    pickFile("nt-upload-image", "nt-image-file", function (file) {
      MB.newTab.picture(file).then(function (url) {
        MB.send({ cmd: "setNewTabWallpaper", dataUrl: url });
      }, function () { toast(MB.t("newtab.pictureFailed")); });
    });
    onClick("nt-clear-image", function () { MB.send({ cmd: "clearNewTabWallpaper" }); });
    onClick("nt-open-newtab", function () { MB.send({ cmd: "newTab" }); });

    greeting.addEventListener("input", function () {
      if (!config) return;
      config.newTab.greetingText = greeting.value.slice(0, 60);
      renderPreview();
      save(350);
    });

    // The picture itself comes with the next state.
    handlers.wallpaperResult = function (msg) {
      toast(MB.t(msg.ok ? "settings.saved" : "newtab.pictureFailed"));
    };

    function renderClock() {
      var nt = config.newTab;
      var now = new Date();
      $("nt-pv-clock").hidden = !nt.showClock;
      setText($("nt-pv-clock"), new Intl.DateTimeFormat(MB.meta.language || undefined, {
        hour: nt.clock24h ? "2-digit" : "numeric",
        minute: "2-digit",
        second: nt.clockSeconds ? "2-digit" : undefined,
        hourCycle: nt.clock24h ? "h23" : "h12",
      }).format(now));
      $("nt-pv-date").hidden = !(nt.showClock && nt.showDate);
      setText($("nt-pv-date"), new Intl.DateTimeFormat(MB.meta.language || undefined, {
        weekday: "long", day: "numeric", month: "long",
      }).format(now));
      var hour = now.getHours();
      var hello = MB.t(hour < 12 ? "newtab.greetingMorning" : hour < 18 ? "newtab.greetingAfternoon" : "newtab.greetingEvening");
      var name = (nt.greetingText || "").trim();
      $("nt-pv-greeting").hidden = !nt.showGreeting;
      setText($("nt-pv-greeting"), name ? hello + ", " + name : hello);
    }

    // Ticks only while the preview is on screen and shows the time.
    function syncClock() {
      var ticking = activeSection === "newtab" && !document.hidden && config && (config.newTab.showClock || config.newTab.showGreeting);
      if (ticking && !clockTimer) clockTimer = setInterval(renderClock, 30000);
      if (!ticking && clockTimer) {
        clearInterval(clockTimer);
        clockTimer = null;
      }
    }
    document.addEventListener("visibilitychange", syncClock);

    function previewLink(title, iconNode) {
      var tile = el("div", "nt-pv-link");
      var box = el("span", "nt-pv-icon");
      box.appendChild(iconNode);
      tile.appendChild(box);
      tile.appendChild(el("span", "nt-pv-name", title));
      return tile;
    }

    function renderLinks() {
      var nt = config.newTab;
      // Two rows at most.
      var links = (config.quickLinks || []).slice(0, nt.linksColumns * 2);
      var box = $("nt-pv-shortcuts");
      box.hidden = !nt.showLinks;
      box.dataset.cols = String(nt.linksColumns);
      box.dataset.shape = nt.linksShape;
      box.dataset.size = nt.linksSize;
      var key = JSON.stringify(links);
      if (key === renderedLinks) return;
      renderedLinks = key;
      var grid = $("nt-pv-links");
      grid.textContent = "";
      links.forEach(function (link) {
        var known = !link.color && LINK_ICONS[MB.hostOf(link.url)];
        var mark;
        if (known) {
          mark = el("img");
          mark.src = "/assets/ql/" + known + ".svg";
          mark.alt = "";
        } else {
          mark = el("span", "nt-pv-mono", MB.monogram(link.title, link.url));
          mark.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(link.url) || link.title || "")));
        }
        var tile = previewLink(link.title, mark);
        if (link.color) {
          tile.firstChild.style.background = link.color;
          tile.firstChild.style.color = MB.contrastRatio(link.color, "#ffffff") >= 3 ? "#ffffff" : "#14171d";
        }
        grid.appendChild(tile);
      });
    }

    function renderBackdrop() {
      var nt = config.newTab;
      var url = nt.backgroundMode === "image" && nt.hasWallpaper && state.wallpaperUrl;
      var mode = nt.page !== "own" || (nt.backgroundMode === "image" && !url) ? "solid" : nt.backgroundMode;
      stage.dataset.bg = mode;
      backdropEl.dataset.grad = String(clamp(nt.gradientPreset, 0, 3));
      backdropEl.style.backgroundSize = nt.imageFit;
      var at = nt.imageFit === "contain" ? "50%" : nt.imagePosition + "%";
      backdropEl.style.backgroundPosition = at + " " + at;
      $("nt-pv-dim").style.opacity = mode === "image" ? String(clamp(nt.imageDim, 0, 85) / 100) : "0";
      var wanted = mode + (mode === "pattern" ? nt.pattern : mode === "image" ? url : "");
      if (wanted === backdrop) return;
      backdrop = wanted;
      backdropEl.innerHTML = mode === "pattern" ? MB.newTab.pattern(nt.pattern, stage.clientWidth / 900) : "";
      backdropEl.style.backgroundImage = mode === "image" ? 'url("' + url.replace(/"/g, "") + '")' : "";
    }

    function renderPreview() {
      var nt = config.newTab;
      renderBackdrop();
      $("nt-pv-page").hidden = nt.page !== "own";
      // The page shows its name only when there is no clock or greeting.
      $("nt-pv-brand").hidden = nt.showClock || nt.showGreeting || !nt.showBrand;
      setText($("nt-pv-wordmark"), MB.meta.appName || "");
      $("nt-pv-search").hidden = !nt.showSearch;
      $("nt-pv-summary").hidden = !nt.showSummary;
      setText($("nt-pv-summary"), MB.plural("newtab.summaryBlocked", state.stats ? state.stats.blocked || 0 : 0));
      $("nt-pv-notes").hidden = !nt.showNotes;
      $("nt-pv-note").hidden = nt.notesCollapsed;
      renderClock();
      renderLinks();
      syncClock();
    }

    function render() {
      var nt = config.newTab;
      $("nt-address-row").hidden = nt.page !== "address";
      if (document.activeElement !== address) address.value = nt.customUrl;
      $("nt-gradient-row").hidden = nt.backgroundMode !== "gradient";
      $("nt-pattern-row").hidden = nt.backgroundMode !== "pattern";
      root.querySelectorAll(".nt-image").forEach(function (row) { row.hidden = nt.backgroundMode !== "image"; });
      $("nt-clear-image").hidden = !nt.hasWallpaper;
      renderChoices.concat(renderRanges, presets).forEach(function (each) { each(); });
      if (document.activeElement !== greeting) greeting.value = nt.greetingText || "";
      renderDependencies(root);
      renderPreview();
    }

    return { render: render, hide: syncClock };
  };

  // ------------------------------------------------------------------
  // 4. Tabs & browsing
  // ------------------------------------------------------------------

  SECTIONS.tabs = function () {
    return { render: function () {} };
  };

  // ------------------------------------------------------------------
  // 5. Search & shortcuts
  // ------------------------------------------------------------------

  // One click adds them: name, keyword, address. `{lang}`: the language of the interface.
  var READY_ENGINES = [
    ["YouTube", "yt", "https://www.youtube.com/results?search_query=%s"],
    ["GitHub", "gh", "https://github.com/search?q=%s"],
    ["Wikipedia", "w", "https://{lang}.wikipedia.org/w/index.php?search=%s"],
    ["Google", "g", "https://www.google.com/search?q=%s"],
    ["Google Maps", "maps", "https://www.google.com/maps/search/%s"],
    ["Reddit", "r", "https://www.reddit.com/search/?q=%s"],
    ["Stack Overflow", "so", "https://stackoverflow.com/search?q=%s"],
    ["MDN", "mdn", "https://developer.mozilla.org/search?q=%s"],
  ];

  SECTIONS.engines = function () {
    var select = $("engine");
    var editor = $("engine-editor");
    var nameInput = $("engine-name");
    var keywordInput = $("engine-keyword");
    var urlInput = $("engine-url");
    var editing = null; // the engine being edited; null for a new one

    function answersAll(engine) {
      return config.search.engine === "custom" && config.search.customUrl === engine.url;
    }

    function keep() {
      render();
      save();
    }

    select.addEventListener("change", function () {
      if (!config) return;
      var own = config.search.engines[select.value];
      config.search.engine = own ? "custom" : select.value;
      if (own) config.search.customUrl = own.url;
      save();
    });

    function say(problem) {
      $("engine-hint").classList.toggle("error", !!problem);
      setText($("engine-hint"), problem || MB.t("settings.engines.urlHint"));
    }

    function openEditor(engine) {
      editing = engine;
      nameInput.value = engine ? engine.name : "";
      keywordInput.value = engine ? engine.keyword : "";
      urlInput.value = engine ? engine.url : "";
      [keywordInput, urlInput].forEach(function (input) { setInvalid(input, false); });
      say("");
      editor.hidden = false;
      nameInput.focus();
    }

    function closeEditor() {
      editing = null;
      editor.hidden = true;
    }

    // Marks the field, says what is wrong and stops the save.
    function refuse(input, text) {
      setInvalid(input, true);
      say(text);
      input.focus();
    }

    function saveEngine() {
      if (!config) return;
      var url = urlInput.value.trim();
      if (url && !/^[a-z][a-z0-9+.-]*:/i.test(url)) url = "https://" + url;
      var keyword = keywordInput.value.trim().toLowerCase();
      var holder = keyword && config.search.engines.filter(function (e) { return e !== editing && e.keyword === keyword; })[0];
      [keywordInput, urlInput].forEach(function (input) { setInvalid(input, false); });
      if (/\s/.test(keyword)) return refuse(keywordInput, MB.t("settings.engines.keywordSpaces"));
      if (holder) return refuse(keywordInput, MB.t("settings.engines.keywordTaken", { name: holder.name }));
      if (!/^https?:\/\/[^\s/?#%]+[/?#]\S*%s/i.test(url)) return refuse(urlInput, MB.t("settings.engines.urlInvalid"));

      var engine = { name: nameInput.value.trim() || MB.hostOf(url), keyword: keyword, url: url };
      var at = config.search.engines.indexOf(editing);
      if (at === -1) {
        config.search.engines.push(engine);
      } else {
        if (answersAll(editing)) config.search.customUrl = url;
        config.search.engines[at] = engine;
      }
      closeEditor();
      keep();
    }

    function removeEngine(engine) {
      MB.confirm({
        title: MB.t("modal.deleteItemTitle", { name: engine.name }),
        confirmLabel: MB.t("modal.delete"),
        onConfirm: function () {
          if (answersAll(engine)) config.search.engine = "duckDuckGo";
          config.search.engines = config.search.engines.filter(function (e) { return e.url !== engine.url || e.keyword !== engine.keyword; });
          closeEditor();
          keep();
        },
      });
    }

    function buildRow(engine) {
      var row = el("div", "setting");
      var text = el("div", "text");
      var name = el("div", "label", engine.name);
      if (engine.keyword) name.appendChild(el("kbd", "keyword", engine.keyword));
      text.appendChild(name);
      text.appendChild(el("div", "hint code", engine.url));
      var tools = el("div", "row-tools");
      tools.appendChild(iconButton("edit", "settings.scripts.edit", function () { openEditor(engine); }));
      tools.appendChild(iconButton("remove", "settings.scripts.delete", function () { removeEngine(engine); }));
      row.appendChild(text);
      row.appendChild(tools);
      return row;
    }

    function render() {
      var engines = config.search.engines;
      select.querySelectorAll(".own").forEach(function (option) { option.remove(); });
      engines.forEach(function (engine, i) {
        var option = el("option", "own", engine.name);
        option.value = String(i);
        select.appendChild(option);
      });
      var own = engines.findIndex(answersAll);
      select.value = own === -1 ? config.search.engine : String(own);

      var list = $("engine-list");
      list.replaceChildren.apply(list, engines.map(buildRow));
      if (!engines.length) list.appendChild(el("p", "empty", MB.t("settings.engines.empty")));

      var ready = $("engine-ready-list");
      ready.textContent = "";
      READY_ENGINES.forEach(function (r) {
        var engine = { name: r[0], keyword: r[1], url: r[2].replace("{lang}", MB.meta.language.split("-")[0]) };
        if (engines.some(function (e) { return e.url === engine.url; })) return;
        // The person may use its keyword for something else.
        if (engines.some(function (e) { return e.keyword === engine.keyword; })) engine.keyword = "";
        ready.appendChild(button("btn", engine.name, function () {
          config.search.engines.push(engine);
          keep();
        }));
      });
      $("engines-ready").hidden = !ready.children.length;
    }

    onClick("engine-add", function () { openEditor(null); });
    onClick("engine-cancel", closeEditor);
    onClick("engine-save", saveEngine);
    [nameInput, keywordInput, urlInput].forEach(function (input) {
      onEnter(input, saveEngine);
      input.addEventListener("input", function () {
        setInvalid(input, false);
        say("");
      });
    });

    var shortcuts = shortcutList();
    return {
      render: function () {
        render();
        shortcuts.render();
      },
      hide: shortcuts.stop,
    };
  };

  // The keys of each command. Rust sees them before this page does: while a button waits, it says
  // which ones were pressed.
  function shortcutList() {
    var rows = {};
    var waiting = null; // the command that gets the next keys

    function nameOf(id) {
      return rows[/^tab-\d$/.test(id) ? "tab-1" : id].name.textContent;
    }

    // Under the name of the command.
    function say(row, text, isProblem) {
      row.hint.hidden = !text;
      row.hint.classList.toggle("error", !!isProblem);
      setText(row.hint, text);
    }

    function wait(id) {
      stop();
      waiting = id;
      MB.send({ cmd: "recordShortcut", on: true });
      var row = rows[id];
      setText(row.button, MB.t("settings.shortcuts.press"));
      row.button.classList.add("waiting");
      say(row, MB.t("settings.shortcuts.cancelHint"));
    }

    function stop() {
      if (!waiting) return;
      var id = waiting;
      waiting = null;
      MB.send({ cmd: "recordShortcut", on: false });
      renderRow(id);
    }

    function change(id, keys) {
      var changes = config.shortcuts;
      Object.keys(changes).forEach(function (other) {
        if (keys && changes[other] === keys) delete changes[other];
      });
      // The keys that an extension asks for come after all others: taking them from one has to be written.
      var taken = state.shortcuts[id].extension && Object.keys(state.shortcuts).some(function (other) {
        return other !== id && state.shortcuts[other].keys.indexOf(keys) !== -1;
      });
      if (keys === state.shortcuts[id].usual && !taken) delete changes[id];
      else changes[id] = keys;
      save();
    }

    function give(id, keys, label) {
      var holder = Object.keys(state.shortcuts).filter(function (other) {
        return other !== id && state.shortcuts[other].keys.indexOf(keys) !== -1;
      })[0];
      if (!holder) return change(id, keys);
      MB.confirm({
        safe: true,
        title: MB.t("settings.shortcuts.takenTitle", { keys: label }),
        desc: MB.t("settings.shortcuts.takenText", { command: nameOf(holder), other: nameOf(id) }),
        confirmLabel: MB.t("settings.shortcuts.take"),
        onConfirm: function () { change(id, keys); },
      });
    }

    handlers.shortcutRecorded = function (msg) {
      if (!waiting) return MB.send({ cmd: "recordShortcut", on: false });
      if (msg.problem) return say(rows[waiting], MB.t("settings.shortcuts.refused"), true);
      var id = waiting;
      stop();
      if (msg.keys !== state.shortcuts[id].keys[0]) give(id, msg.keys, msg.label);
    };

    // What Rust leaves to the page: Escape, and keys that no command can have.
    function onKey(e) {
      if (waiting !== this.closest("[data-command]").dataset.command) return;
      var held = e.ctrlKey || e.metaKey || e.altKey;
      if (MB.isTab(e) && !held) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") stop();
      else if (!/^(Control|Shift|Alt|AltGraph|Meta)$/.test(e.key)) {
        say(rows[waiting], MB.t(held ? "settings.shortcuts.refused" : "settings.shortcuts.writes"), true);
      }
    }

    document.querySelectorAll("#shortcut-list [data-command]").forEach(setUp);

    function setUp(node) {
      var id = node.dataset.command;
      var text = node.querySelector(".text");
      var row = rows[id] = { name: text.querySelector(".label"), hint: el("div", "hint") };
      text.appendChild(row.hint);
      if (id === "tab-1") {
        row.fixed = node.appendChild(el("div", "keys fixed"));
        return;
      }
      var tools = node.appendChild(el("div", "row-tools"));
      row.restore = iconButton("restore", "settings.shortcuts.restore", function () {
        give(id, state.shortcuts[id].usual, state.shortcuts[id].usualLabel);
      });
      row.remove = iconButton("remove", "settings.shortcuts.remove", function () { change(id, ""); });
      row.button = button("btn keys", "", function () { if (waiting !== id) wait(id); });
      row.button.setAttribute("aria-labelledby", row.name.id + " keys-" + id);
      row.button.id = "keys-" + id;
      row.button.addEventListener("keydown", onKey);
      row.button.addEventListener("blur", stop);
      [row.restore, row.remove, row.button].forEach(function (b) { tools.appendChild(b); });
    }

    // The commands of the extensions come and go with them.
    function renderExtensions() {
      var group = $("extension-shortcuts");
      if (!group) return;
      var card = group.querySelector(".card");
      var ids = Object.keys(state.shortcuts).filter(function (id) { return state.shortcuts[id].extension; });
      card.querySelectorAll("[data-command]").forEach(function (node) {
        if (ids.indexOf(node.dataset.command) !== -1) return;
        delete rows[node.dataset.command];
        node.remove();
      });
      ids.forEach(function (id, n) {
        if (!rows[id]) {
          var node = el("div", "setting"), text = el("div", "text"), name = el("div", "label");
          node.dataset.command = id;
          name.id = "extension-command-" + n + "-" + card.childElementCount;
          text.appendChild(name);
          node.appendChild(text);
          card.appendChild(node);
          setUp(node);
        }
        var now = state.shortcuts[id];
        setText(rows[id].name, now.extension + ": " + (now.name || MB.t("settings.shortcuts.activate")));
      });
      group.hidden = !ids.length;
    }

    function renderRow(id) {
      var row = rows[id];
      var now = state.shortcuts[id];
      if (row.fixed) {
        var labels = [];
        for (var n = 1; n <= 8; n++) labels.push(state.shortcuts["tab-" + n].labels[0]);
        var all = labels.every(Boolean);
        return setText(row.fixed, all ? labels[0] + " … " + labels[7] : labels.filter(Boolean).join(", "));
      }
      if (waiting === id) return;
      setText(row.button, now.labels[0] || MB.t("settings.shortcuts.set"));
      row.button.classList.remove("waiting");
      row.button.classList.toggle("ghost", !now.labels.length);
      say(row, now.labels.length > 1 ? MB.t("settings.shortcuts.also", { keys: now.labels[1] }) : "");
      row.remove.hidden = !now.keys.length;
      row.restore.hidden = !now.usual || now.keys[0] === now.usual;
      row.restore.title = MB.t("settings.shortcuts.restore", { keys: now.usualLabel });
      row.restore.setAttribute("aria-label", row.restore.title);
    }

    onClick("shortcuts-restore", function () {
      MB.confirm({
        safe: true,
        title: MB.t("settings.shortcuts.restoreAll"),
        desc: MB.t("settings.shortcuts.restoreAllText"),
        confirmLabel: MB.t("settings.shortcuts.restoreAll"),
        onConfirm: function () {
          config.shortcuts = {};
          save();
        },
      });
    });

    return {
      stop: stop,
      render: function () {
        renderExtensions();
        Object.keys(rows).forEach(renderRow);
        $("shortcuts-restore").disabled = !Object.keys(config.shortcuts).length;
      },
    };
  }

  // ------------------------------------------------------------------
  // 6. On startup
  // ------------------------------------------------------------------

  function normalizeStartupUrl(raw) {
    var s = raw.trim();
    if (!s) return "";
    if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) s = "https://" + s;
    try {
      var url = new URL(s);
      return url.protocol === "http:" || url.protocol === "https:" ? url.href : "";
    } catch (_) {
      return "";
    }
  }

  SECTIONS.startup = function () {
    var input = $("startup-page-input");
    var autostart = $("start-with-os");
    // "Specific pages" is chosen but there is no page yet: nothing to save.
    var choosingPages = false;

    AFTER_CHANGE.startupBehavior = function (mode) {
      choosingPages = mode === "pages" && !config.startupPages.length;
      config.startupBehavior = mode;
      config.performance.restoreTabs = mode === "restore";
      render();
      if (choosingPages) input.focus();
      return !choosingPages;
    };

    function addPage() {
      if (!config) return;
      var url = normalizeStartupUrl(input.value);
      setInvalid(input, !url);
      if (!url) {
        input.focus();
        return;
      }
      input.value = "";
      if (config.startupPages.indexOf(url) === -1) config.startupPages.push(url);
      config.startupBehavior = "pages";
      config.performance.restoreTabs = false;
      choosingPages = false;
      render();
      save();
    }

    function removePage(url) {
      config.startupPages = config.startupPages.filter(function (page) { return page !== url; });
      choosingPages = !config.startupPages.length;
      render();
      save();
    }

    onClick("startup-page-add", addPage);
    onEnter(input, addPage);
    input.addEventListener("input", function () { setInvalid(input, false); });
    onClick("startup-use-open", function () {
      choosingPages = false;
      MB.send({ cmd: "useOpenPagesForStartup" });
    });
    if (MB.meta.profiles) onClick("open-profiles", function () { MB.send({ cmd: "profile", act: "show" }); });
    // Both are of the program, and set in the main profile.
    var defaultBrowser = null;
    if (autostart) {
      autostart.addEventListener("change", function () {
        MB.send({ cmd: "setAutostart", enabled: autostart.checked });
      });
      defaultBrowser = MB.defaultBrowser($("default-browser-state"), $("default-browser"));
      handlers.defaultBrowser = defaultBrowser.receive;
    }

    function render() {
      var mode = choosingPages ? "pages" : config.startupBehavior;
      document.querySelectorAll('input[name="startupBehavior"]').forEach(function (r) { r.checked = r.value === mode; });
      $("startup-pages-panel").hidden = mode !== "pages";

      var list = $("startup-pages-list");
      list.textContent = "";
      config.startupPages.forEach(function (url) {
        var row = el("div", "startup-page");
        row.appendChild(el("span", "", url));
        row.appendChild(iconButton("remove", "settings.startup.removePage", function () { removePage(url); }));
        list.appendChild(row);
      });
      if (!config.startupPages.length) list.appendChild(el("p", "hint", MB.t("settings.startup.emptyPages")));

      if (!autostart) return;
      autostart.checked = state.autostartEnabled && !state.autostartBlocked;
      setStatus($("start-with-os-hint"), state.autostartBlocked ? MB.t("settings.startup.startWithOsBlocked") : "");
      defaultBrowser.render();
    }

    return { render: render };
  };

  handlers.autostartResult = function (msg) {
    state.autostartBlocked = typeof msg.blocked === "boolean" ? msg.blocked : !msg.ok && state.autostartBlocked;
    state.autostartEnabled = !!msg.enabled && !state.autostartBlocked;
    rerender("startup");
    if (msg.ok) toast(MB.t("settings.saved"));
    else if (msg.error) toast(String(msg.error));
  };

  // ------------------------------------------------------------------
  // 7. Performance & memory
  // ------------------------------------------------------------------

  var ENERGY_MODES = {
    off: "settings.performance.energyOff",
    below20: "settings.performance.energyBelow20",
    onBattery: "settings.performance.energyOnBattery",
    always: "settings.performance.energyAlways",
  };

  SECTIONS.performance = function () {
    var renderedModes = "";
    onClick("sleep-now", function () { MB.send({ cmd: "sleepInactiveTabs" }); });
    // Only Linux plays videos with packages of the system.
    var videos = $("video-packages") ? MB.videos($("video-packages"), { none: true }) : null;
    handlers.videoPackages = function (msg) { if (videos) videos.receive(msg); };

    function powerText() {
      var power = state.powerStatus;
      if (!power.hasBattery) return "";
      var known = typeof power.batteryPercent === "number";
      if (power.onBattery) return known ? MB.t("settings.performance.energyBatteryPct", { pct: power.batteryPercent }) : "";
      return known
        ? MB.t("settings.performance.energyPluggedPct", { pct: power.batteryPercent })
        : MB.t("settings.performance.energyPlugged");
    }

    return {
      show: function () { MB.send({ cmd: "getPowerStatus" }); },
      render: function () {
        // Battery modes only exist on devices that have one.
        var modes = state.availableEnergyModes;
        var list = $("energy-mode-list");
        if (renderedModes !== modes.join()) {
          renderedModes = modes.join();
          list.querySelectorAll(".choice").forEach(function (row) { row.remove(); });
          modes.forEach(function (mode) {
            list.appendChild(choiceRow("performance.energySaver.mode", mode, ENERGY_MODES[mode]));
          });
          MB.applyI18n(list);
        }
        var current = modes.indexOf(config.performance.energySaver.mode) === -1 ? "off" : config.performance.energySaver.mode;
        list.querySelectorAll('input[type="radio"]').forEach(function (r) { r.checked = r.value === current; });
        setText($("energy-status"), [
          MB.t(state.energySaverActive ? "settings.performance.energyStatusActive" : "settings.performance.energyStatusIdle"),
          powerText(),
        ].join(" ").trim());

        if (state.stats) {
          setText($("tab-status"), MB.t("settings.performance.status", { awake: state.stats.awake, sleeping: state.stats.sleeping }));
        }
        if (videos) videos.render();
      },
    };
  };

  handlers.tabCounts = function (msg) {
    if (!state.stats) return;
    state.stats.awake = msg.awake;
    state.stats.sleeping = msg.sleeping;
    rerender("performance");
  };

  handlers.powerStatus = function (msg) {
    if (msg.status) state.powerStatus = msg.status;
    state.energySaverActive = !!msg.active;
    if (Array.isArray(msg.availableModes)) state.availableEnergyModes = msg.availableModes;
    rerender("performance");
  };

  // ------------------------------------------------------------------
  // 8. Privacy & security
  // ------------------------------------------------------------------

  // [Standard, Strict] value of every protection the level controls.
  var PRIVACY_LEVELS = {
    adBlocker: [true, true],
    resistFingerprinting: [false, true],
    blockWebgl: [false, true],
    blockWebgpu: [false, true],
    webrtcIpProtection: [true, true],
    webrtcRelayOnly: [false, true],
    blockHardwareSensors: [false, true],
    blockBeaconPing: [true, true],
    clipboardPermissionsGuard: [false, true],
    httpsOnly: [false, true],
    stripTrackingParams: [true, true],
    strictReferrer: [true, true],
    globalPrivacyControl: [true, true],
    doNotTrack: [false, true],
    blockThirdPartyCookies: [true, true],
  };

  function syncPrivacyProfile() {
    var matches = function (level) {
      return Object.keys(PRIVACY_LEVELS).every(function (key) {
        return !!config.privacy[key] === PRIVACY_LEVELS[key][level];
      });
    };
    config.privacy.profile = matches(0) ? "standard" : matches(1) ? "strict" : "custom";
    document.querySelectorAll('input[name="privacy.profile"]').forEach(function (r) {
      r.checked = r.value === config.privacy.profile;
    });
  }

  AFTER_CHANGE["privacy.profile"] = function (profile) {
    if (profile === "custom") return;
    Object.keys(PRIVACY_LEVELS).forEach(function (key) {
      config.privacy[key] = PRIVACY_LEVELS[key][profile === "strict" ? 1 : 0];
    });
    config.adblock.enabled = config.privacy.adBlocker;
    renderControls($("privacy"));
  };

  SECTIONS.privacy = function () {
    var rules = $("adblock-custom-rules");
    var clearError = false;
    var listWait = MB.steady();
    var listResult = ""; // of the last check: "" | updated | upToDate | updatedPartly | updateError
    var ours = null; // what was decided for each site, and what the engine keeps itself (Windows)
    var engines = [];

    // Filter lists
    rules.addEventListener("input", function () {
      if (!config) return;
      config.adblock.customRules = rules.value;
      save(400);
    });
    onClick("update-adblock-lists", function () { MB.send({ cmd: "updateAdblockLists" }); });
    handlers.adblockLists = function (msg) {
      settle(listWait, msg.lists.checking, function () {
        state.adblockLists = msg.lists;
        listResult = msg.lists.checking ? "" : msg.result || listResult;
        renderLists();
      });
    };

    function renderLists() {
      var lists = state.adblockLists;
      var rules = lists.rules.toLocaleString(MB.meta.language || undefined);
      setText($("adblock-in-use"), [
        lists.inUse.join(", ") || MB.t("settings.adblock.onlyBuiltIn"),
        lists.rules ? MB.t("settings.adblock.ruleCount", { count: rules }) : "",
      ].filter(Boolean).join(". "));
      var missing = $("adblock-missing");
      var lines = lists.missing.map(function (list) {
        return MB.t("settings.adblock." + (list.kept ? "listOld" : "listMissing"), { name: list.name }) +
          " " + MB.t("settings.adblock.reasons." + list.reason);
      });
      if (lines.length && lists.triesAgain) lines.push(MB.t("settings.adblock.triesAgain"));
      missing.replaceChildren.apply(missing, lines.map(function (line) { return el("div", "", line); }));
      missing.hidden = !lines.length;
      var status = lists.checking ? "updating" : listResult;
      setStatus(
        $("adblock-update-status"),
        status ? MB.t("settings.adblock." + status) : "",
        status === "updateError" || status === "updatedPartly" ? "error" : status === "updated" ? "ok" : ""
      );
      $("update-adblock-lists").disabled = !!lists.checking;
    }

    function renderAllowedSites() {
      var list = $("paused-sites");
      list.textContent = "";
      config.privacy.pausedSites.forEach(function (host) {
        var row = el("li");
        row.appendChild(el("span", "", host));
        row.appendChild(button("btn ghost", MB.t("settings.privacy.resume"), function () {
          config.privacy.pausedSites = config.privacy.pausedSites.filter(function (h) { return h !== host; });
          var exception = config.privacy.siteExceptions && config.privacy.siteExceptions[host];
          if (exception) exception.pauseAdblock = false;
          renderAllowedSites();
          save();
        }));
        list.appendChild(row);
      });
      list.hidden = !list.childNodes.length;
      setText($("paused-sites-hint"), MB.t(list.hidden ? "settings.adblock.noAllowedSites" : "settings.privacy.pausedSitesHint"));
    }

    // Permissions of sites
    var askedForAnswers = false;
    function askForAnswers() {
      if (!config || document.hidden || activeSection !== "privacy" || state.isPrivate) return;
      askedForAnswers = true;
      MB.send({ cmd: "getSiteAnswers" });
    }
    document.addEventListener("visibilitychange", askForAnswers);
    handlers.siteAnswers = function (msg) {
      if (msg.engine) engines = msg.answers;
      else ours = msg.answers;
      renderAnswers();
    };

    // The name of an answer is a right ("camera") or a kind of link ("handler:mailto", "outside:zoommtg").
    function nameOf(answer) {
      var parts = answer.name.split(":"), scheme = parts[1];
      return MB.t("settings.permissions.names." + parts[0] + (scheme === "mailto" ? "Mail" : ""), { scheme: scheme });
    }

    function renderAnswers() {
      if (!ours) return;
      var list = $("site-answers"), seen = {};
      list.textContent = "";
      ours.concat(engines).filter(function (answer) {
        var key = answer.origin + " " + answer.name;
        return !seen[key] && (seen[key] = true);
      }).sort(function (a, b) {
        return a.origin < b.origin ? -1 : a.origin > b.origin ? 1 : 0;
      }).forEach(function (answer) {
        var site = answer.origin.replace("https://", ""), right = nameOf(answer);
        var row = el("li"), text = el("span", "site-answer", site);
        text.appendChild(el("span", "hint", MB.t("settings.permissions." + (answer.allow ? "allowed" : "blocked"), { right: right })));
        var remove = iconButton("remove", "settings.permissions.remove", function () {
          var other = function (a) { return a.origin !== answer.origin || a.name !== answer.name; };
          ours = ours.filter(other);
          engines = engines.filter(other);
          MB.send({ cmd: "forgetSiteAnswer", origin: answer.origin, name: answer.name });
          var next = Array.prototype.indexOf.call(list.children, row);
          renderAnswers();
          var rows = list.children;
          (rows.length ? rows[Math.min(next, rows.length - 1)].querySelector("button") : $("refuse-rights").querySelector("input")).focus();
        });
        remove.setAttribute("aria-label", MB.t("settings.permissions.removeOf", { right: right, site: site }));
        row.append(text, remove);
        list.appendChild(row);
      });
      list.hidden = !list.childNodes.length;
      setText($("site-answers-hint"), MB.t(list.hidden ? "settings.permissions.none" : "settings.permissions.hint"));
    }

    // Browsing data
    function renderClearHint() {
      $("clear-hint").classList.toggle("error", clearError);
      setText($("clear-hint"), MB.t(clearError ? "settings.privacy.clearNothing" : "settings.privacy.clearDataHint"));
    }
    $("clear-kinds").addEventListener("change", function () {
      clearError = false;
      renderClearHint();
    });

    onClick("clear-data", function () {
      var message = { cmd: "clearBrowsingData", range: $("clear-range").value };
      var items = [];
      $("clear-kinds").querySelectorAll("input").forEach(function (box) {
        message[box.value] = box.checked;
        if (box.checked) items.push(box.nextElementSibling.textContent);
      });
      clearError = !items.length;
      renderClearHint();
      if (clearError) return;
      MB.confirm({
        title: MB.t("modal.clearTitle"),
        desc: MB.t("modal.clearSummary", { range: MB.t("settings.privacy.ranges." + message.range) }),
        items: items,
        ack: MB.t("modal.clearAcknowledge"),
        confirmLabel: MB.t("modal.clearFinalButton"),
        onConfirm: function () { MB.send(message); },
      });
    });

    onClick("delete-all-bookmarks", function () {
      MB.confirm({
        title: MB.t("modal.dangerTitleBookmarks"),
        desc: MB.t("modal.dangerDescBookmarks"),
        word: MB.t("modal.confirmWordDelete"),
        confirmLabel: MB.t("modal.deleteBookmarks"),
        onConfirm: function () { MB.send({ cmd: "deleteAllBookmarks", confirm: "DELETE" }); },
      });
    });
    onClick("factory-reset", function () {
      MB.confirm({
        title: MB.t("modal.dangerTitleFactory"),
        desc: MB.t("modal.dangerDescFactory"),
        word: MB.t("modal.confirmWordReset"),
        confirmLabel: MB.t("modal.eraseProfile"),
        onConfirm: function () { MB.send({ cmd: "factoryReset", confirm: "RESET" }); },
      });
    });

    return {
      render: function () {
        if (document.activeElement !== rules) rules.value = config.adblock.customRules || "";
        if (state.stats) setText($("blocked-count"), MB.t("settings.privacy.blockedCount", { count: state.stats.blocked }));
        // Windows only. Private windows never use it.
        var smartScreen = $("smart-screen");
        if (smartScreen) {
          smartScreen.classList.toggle("disabled", !!state.isPrivate);
          smartScreen.querySelector("input").disabled = !!state.isPrivate;
        }
        renderClearHint();
        renderLists();
        renderAllowedSites();
        renderAnswers();
        if (!askedForAnswers) askForAnswers();
      },
      show: askForAnswers,
    };
  };

  // ------------------------------------------------------------------
  // Time Machine
  // ------------------------------------------------------------------

  SECTIONS.timemachine = function () {
    var usage = null;
    var asked = 0;

    function ask(what, done) {
      asked += 1;
      waiting[asked] = done;
      MB.send({ cmd: "timeMachine", n: asked, ask: { what: what } });
    }
    var waiting = {};
    handlers.timeMachine = function (msg) {
      var done = waiting[msg.n];
      delete waiting[msg.n];
      if (done) done(msg.ok ? msg.data : null);
    };
    // Another page saved or deleted something.
    handlers.timeMachineChanged = function () { if (activeSection === "timemachine") measure(); };

    function measure() {
      if (state.isPrivate) return;
      ask("usage", function (data) {
        usage = data;
        renderUsage();
      });
    }

    function renderUsage() {
      if (!usage) return;
      var limit = config.timeMachine.limitMb * 1024 * 1024;
      setText($("machine-used"), MB.t("settings.machine.usedOf", {
        used: size(usage.used), limit: size(limit), snapshots: usage.snapshots, pinned: usage.pinned,
      }));
      $("machine-bar").style.transform = "scaleX(" + Math.min(1, usage.used / limit) + ")";
      $("machine-clear").disabled = usage.snapshots <= usage.pinned;
    }
    function size(bytes) {
      var mb = bytes / 1024 / 1024;
      if (mb >= 1024) return MB.t("downloads.gb", { n: (Math.round(mb / 102.4) / 10).toLocaleString(MB.meta.language) });
      return MB.t("downloads.mb", { n: (Math.round(mb * 10) / 10).toLocaleString(MB.meta.language) });
    }

    onClick("machine-clear", function () {
      MB.confirm({
        title: MB.t("settings.machine.clearTitle"),
        desc: MB.t("settings.machine.clearDesc", { count: usage ? usage.snapshots - usage.pinned : 0 }),
        confirmLabel: MB.t("settings.machine.clearYes"),
        onConfirm: function () {
          ask("deleteUnpinned", function (data) {
            toast(MB.t(data ? "settings.machine.cleared" : "settings.privacy.clearFailed"));
            usage = data || usage;
            renderUsage();
          });
        },
      });
    });

    function renderSites(id, name, removeKey) {
      var list = $(id);
      list.textContent = "";
      config.timeMachine[name].forEach(function (site) {
        var row = el("li");
        row.appendChild(el("span", "", site));
        var remove = button("btn ghost", MB.t(removeKey), function () {
          config.timeMachine[name] = config.timeMachine[name].filter(function (s) { return s !== site; });
          renderSites(id, name, removeKey);
          save();
        });
        remove.setAttribute("aria-label", MB.t(removeKey) + ": " + site);
        row.appendChild(remove);
        list.appendChild(row);
      });
      list.hidden = !list.childNodes.length;
    }

    var input = $("never-site");
    input.addEventListener("input", function () { setInvalid(input, false); });
    $("never-form").addEventListener("submit", function (e) {
      e.preventDefault();
      var typed = input.value.trim().toLowerCase();
      if (!typed) return;
      var host;
      try { host = new URL(typed.indexOf("://") > 0 ? typed : "https://" + typed).hostname.replace(/^www\./, ""); } catch (_) { host = ""; }
      setInvalid(input, host.indexOf(".") < 1);
      if (host.indexOf(".") < 1) return;
      if (config.timeMachine.never.indexOf(host) < 0) config.timeMachine.never.unshift(host);
      input.value = "";
      renderSites("never-sites", "never", "settings.machine.remove");
      save();
    });

    return {
      render: function () {
        renderSites("never-sites", "never", "settings.machine.remove");
        renderSites("watched-sites", "watched", "settings.machine.unwatch");
        setText($("watched-hint"), MB.t(config.timeMachine.watched.length ? "settings.machine.watchedSitesHint" : "settings.machine.noWatched"));
        if (usage) renderUsage();
        else measure();
      },
    };
  };

  function clearedToast(doneKey) {
    return function (msg) {
      toast(MB.t(msg.private ? "settings.privacy.privateNotice" : msg.ok ? doneKey : "settings.privacy.clearFailed"));
    };
  }
  handlers.privateRefused = clearedToast("");
  // Files and passwords share this answer: the section that is open shows it.
  handlers.importFailed = function (msg) {
    if (activeSection === "migration") handlers.importResult(Object.assign({ ok: false }, msg));
    else toast(MB.t("settings.migration.importFailed", { error: msg.error || "" }));
  };
  handlers.cleared = clearedToast("settings.privacy.cleared");
  handlers.bookmarksDeleted = clearedToast("settings.privacy.bookmarksDeleted");
  handlers.factoryResetDone = clearedToast("settings.privacy.profileErased");

  // ------------------------------------------------------------------
  // 9. Autofill & vault (asked from Rust only when the section opens)
  // ------------------------------------------------------------------

  function formatExpiry(month, year) {
    return month && year ? String(month).padStart(2, "0") + "/" + String(year).slice(-2) : "";
  }

  function parseExpiry(raw) {
    var m = /^(\d{1,2})\s*\/\s*(\d{2,4})$/.exec(raw);
    if (!m) return { month: 0, year: 0 };
    var year = Number(m[2]);
    return { month: Math.max(1, Math.min(12, Number(m[1]))), year: year > 0 && year < 100 ? year + 2000 : year };
  }

  // One entry per tab. `fields`: [id suffix, label key, entry key, attributes].
  // `read` turns trimmed form values into an entry, or names the field to fix.
  // `row` describes an entry in the list. Its secret (`secret` names the field) is asked for when the
  // person shows, copies or edits it.
  var VAULT = {
    passwords: {
      kind: "password",
      cmd: "Password",
      prefix: "vp",
      secret: "password",
      fields: [
        ["origin", "siteUrl", "origin", { placeholder: "https://example.com" }],
        ["username", "username", "username", {}],
        ["password", "password", "password", { type: "password", autocomplete: "new-password", secret: true }],
        ["note", "note", "note", {}],
      ],
      read: function (v) {
        if (!v.origin) return "origin";
        if (!/^https?:\/\//i.test(v.origin)) v.origin = "https://" + v.origin;
        return Object.assign(v, { updatedAt: 0 });
      },
      search: ["origin", "username", "note"],
      row: function (item) {
        var host = MB.hostOf(item.origin) || item.origin || "";
        return { site: item.origin, title: host, sub: item.username, note: item.note };
      },
    },
    payments: {
      kind: "payment",
      cmd: "Payment",
      prefix: "vpay",
      secret: "number",
      fields: [
        ["nickname", "cardNickname", "nickname", {}],
        ["holder", "cardholder", "cardholder", {}],
        ["number", "cardNumber", "number", { inputMode: "numeric" }],
        ["expiry", "cardExpiry", "expiry", { maxLength: 7 }],
      ],
      open: function (item) { return Object.assign({ expiry: formatExpiry(item.expMonth, item.expYear) }, item); },
      read: function (v) {
        var digits = v.number.replace(/\D+/g, "");
        if (digits.length < 4) return "number";
        var expiry = parseExpiry(v.expiry);
        return {
          nickname: v.nickname,
          cardholder: v.cardholder,
          brand: "",
          last4: digits.slice(-4),
          number: digits,
          expMonth: expiry.month,
          expYear: expiry.year,
        };
      },
      search: ["nickname", "cardholder", "brand", "last4"],
      row: function (item) {
        var masked = "•••• " + (item.last4 || "");
        var expiry = formatExpiry(item.expMonth, item.expYear);
        return {
          title: item.nickname || item.cardholder || masked,
          sub: [item.brand, masked].filter(Boolean).join(" "),
          note: expiry && MB.t("settings.autofill.expiresOn", { date: expiry }),
          copyOnly: true,
        };
      },
    },
    contacts: {
      kind: "contact",
      cmd: "Contact",
      prefix: "vcon",
      fields: [
        ["label", "contactLabel", "label", {}],
        ["fullname", "fullName", "fullName", {}],
        ["email", "email", "email", { type: "email" }],
        ["phone", "phone", "phone", { type: "tel" }],
        ["street", "street", "street", {}],
        ["city", "city", "city", {}],
        ["postal", "postalCode", "postalCode", {}],
        ["country", "country", "country", {}],
      ],
      read: function (v) { return v.fullName || v.label || v.email ? v : "fullname"; },
      search: ["label", "fullName", "email", "phone", "street", "city", "country"],
      row: function (item) {
        return {
          title: item.label || item.fullName || item.email || "",
          sub: [item.label && item.fullName, item.email, item.phone].filter(Boolean).join(", "),
          note: [item.street, item.city, item.postalCode, item.country].filter(Boolean).join(", "),
        };
      },
    },
    documents: {
      kind: "document",
      cmd: "Document",
      prefix: "vdoc",
      secret: "number",
      fields: [
        ["label", "docLabel", "label", {}],
        ["type", "docType", "docType", {}],
        ["number", "docNumber", "number", {}],
        ["country", "country", "country", {}],
        ["issued", "docIssued", "issuedAt", { placeholder: "YYYY-MM-DD" }],
        ["expires", "docExpires", "expiresAt", { placeholder: "YYYY-MM-DD" }],
        ["notes", "note", "notes", {}],
      ],
      read: function (v) {
        if (!v.label && !v.number) return "label";
        v.label = v.label || v.docType;
        return v;
      },
      search: ["label", "docType", "country", "notes"],
      row: function (item) {
        return {
          title: item.label || item.docType || "",
          sub: [item.label && item.docType, item.country, item.expiresAt && MB.t("settings.autofill.expiresOn", { date: item.expiresAt })].filter(Boolean).join(", "),
          note: item.notes,
        };
      },
    },
  };
  var VAULT_TABS = Object.keys(VAULT);

  function vaultTabFor(kind) {
    return VAULT_TABS.filter(function (tab) { return VAULT[tab].kind === kind; })[0];
  }

  SECTIONS.autofill = function () {
    var requested = false;
    var panes = {}; // built the first time their tab opens
    var entries = {};
    var counts = {};
    var asked = {};
    VAULT_TABS.forEach(function (tab) { entries[tab] = []; });

    function askSecret(kind, id, then) {
      asked[kind + id] = then;
      MB.send({ cmd: "vaultSecret", kind: kind, id: id });
    }

    handlers.vaultSecret = function (msg) {
      var then = asked[msg.kind + msg.id];
      delete asked[msg.kind + msg.id];
      if (msg.ok && then) then(msg.secret);
      else if (!msg.ok) toast(msg.error || MB.t("settings.autofill.actionFailed"));
    };

    [0, 15, 30, 60].forEach(function (secs) {
      var option = el("option");
      option.value = String(secs);
      $("autofill-clipboard-clear").appendChild(option);
    });

    function buildPane(tab) {
      var spec = VAULT[tab];
      var pane = $("vault-pane-" + tab);
      var id = function (suffix) { return spec.prefix + "-" + suffix; };
      var revealed = {};
      var editing = 0;

      // Search and Add
      var toolbar = el("div", "vault-toolbar");
      var searchBox = el("label", "list-search");
      var search = el("input");
      search.type = "search";
      search.id = id("search");
      search.spellcheck = false;
      search.autocomplete = "off";
      search.setAttribute("data-i18n-placeholder", "settings.autofill.searchPlaceholder");
      search.addEventListener("input", renderList);
      searchBox.appendChild(icon("search"));
      searchBox.appendChild(search);
      var add = button("btn primary", null, function () { openForm(null); });
      add.id = id("add-btn");
      add.setAttribute("data-i18n", "settings.autofill.addEntry");
      toolbar.appendChild(searchBox);
      toolbar.appendChild(add);

      // Form
      var form = el("form", "card form");
      form.id = id("form");
      form.hidden = true;
      var grid = el("div", "form-grid");
      var inputs = {};
      spec.fields.forEach(function (field) {
        var attrs = Object.assign({ type: "text", autocomplete: "off", spellcheck: false }, field[3]);
        var group = el("div", "field-group");
        var caption = label("label", "", "settings.autofill." + field[1]);
        var input = inputs[field[0]] = el("input", "field");
        var secret = attrs.secret;
        delete attrs.secret;
        input.id = caption.htmlFor = id(field[0]);
        Object.assign(input, attrs);
        input.addEventListener("input", function () { setInvalid(input, false); });
        group.appendChild(caption);
        if (secret) {
          var line = el("div", "field-row");
          var toggle = button("btn", null, function () { setVisible(input.type === "password"); });
          toggle.id = id("password-toggle");
          line.appendChild(input);
          line.appendChild(toggle);
          group.appendChild(line);
        } else {
          group.appendChild(input);
        }
        grid.appendChild(group);
      });

      function setVisible(on) {
        var toggle = $(id("password-toggle"));
        if (!toggle) return;
        inputs.password.type = on ? "text" : "password";
        toggle.setAttribute("data-i18n", on ? "settings.autofill.hide" : "settings.autofill.reveal");
        toggle.textContent = MB.t(toggle.getAttribute("data-i18n"));
      }

      var actions = el("div", "form-actions");
      var cancel = button("btn ghost", null, closeForm);
      cancel.id = id("cancel");
      cancel.setAttribute("data-i18n", "settings.autofill.cancel");
      var submit = label("button", "btn primary", "settings.autofill.save");
      submit.id = id("save");
      actions.appendChild(cancel);
      actions.appendChild(submit);
      form.appendChild(grid);
      form.appendChild(actions);
      form.noValidate = true;
      form.addEventListener("submit", function (e) {
        e.preventDefault();
        var values = {};
        spec.fields.forEach(function (field) {
          var raw = inputs[field[0]].value;
          values[field[2]] = field[2] === "password" ? raw : raw.trim();
        });
        var entry = spec.read(values);
        if (typeof entry === "string") {
          setInvalid(inputs[entry], true);
          inputs[entry].focus();
          return;
        }
        MB.send({ cmd: "vaultSave" + spec.cmd, entry: Object.assign({ id: editing, createdAt: 0 }, entry) });
      });

      function openForm(item) {
        editing = item ? item.id : 0;
        var values = item ? (spec.open ? spec.open(item) : item) : {};
        spec.fields.forEach(function (field) {
          inputs[field[0]].value = values[field[2]] || "";
          setInvalid(inputs[field[0]], false);
        });
        form.hidden = false;
        setVisible(false);
        inputs[spec.fields[0][0]].focus();
      }

      // Secrets never linger in a hidden form, and a saved one is no longer the one that is shown.
      function closeForm() {
        editing = 0;
        revealed = {};
        form.hidden = true;
        spec.fields.forEach(function (field) { inputs[field[0]].value = ""; });
      }

      var list = el("div", "card");
      list.id = id("list");

      function buildRow(item) {
        var info = spec.row(item);
        var row = el("div", "vault-row");
        if (info.site) {
          var site = el("span", "site-icon");
          site.style.setProperty("--hue", String(MB.hueFor(info.title)));
          site.appendChild(el("span", "mono", MB.monogram(info.site, info.site)));
          row.appendChild(site);
        }
        var text = el("div", "text");
        text.appendChild(el("div", "label", info.title));
        if (info.sub) text.appendChild(el("div", "hint", info.sub));
        if (revealed[item.id]) text.appendChild(el("div", "hint secret", revealed[item.id]));
        if (info.note) text.appendChild(el("div", "hint", info.note));
        row.appendChild(text);

        var tools = el("div", "row-tools");
        if (item.hasSecret && !info.copyOnly) {
          tools.appendChild(iconButton(revealed[item.id] ? "hide" : "show", revealed[item.id] ? "settings.autofill.hide" : "settings.autofill.reveal", function () {
            var show = function (value) {
              revealed[item.id] = value;
              var next = buildRow(item);
              row.replaceWith(next);
              next.querySelector(".row-action").focus();
            };
            if (revealed[item.id]) show(null);
            else askSecret(spec.kind, item.id, show);
          }));
        }
        if (item.hasSecret) {
          tools.appendChild(iconButton("copy", "settings.autofill.copy", function () {
            MB.send({ cmd: "vaultSecret", kind: spec.kind, id: item.id, copy: true });
          }));
        }
        var edit = iconButton("edit", "settings.autofill.edit", function () {
          if (!item.hasSecret) return openForm(item);
          askSecret(spec.kind, item.id, function (value) {
            var whole = Object.assign({}, item);
            whole[spec.secret] = value;
            openForm(whole);
          });
        });
        var remove = iconButton("remove", "settings.autofill.delete", function () {
          MB.confirm({
            title: MB.t("modal.deleteItemTitle", { name: info.title }),
            desc: MB.t("modal.deleteVaultItemDesc"),
            confirmLabel: MB.t("modal.delete"),
            onConfirm: function () { MB.send({ cmd: "vaultDelete" + spec.cmd, id: item.id }); },
          });
        });
        edit.disabled = remove.disabled = state.isPrivate;
        tools.appendChild(edit);
        tools.appendChild(remove);
        row.appendChild(tools);
        return row;
      }

      function renderList() {
        var query = search.value.trim().toLowerCase();
        var found = entries[tab].filter(function (item) {
          return !query || spec.search.map(function (key) { return item[key] || ""; }).join(" ").toLowerCase().indexOf(query) !== -1;
        });
        list.textContent = "";
        found.forEach(function (item) { list.appendChild(buildRow(item)); });
        if (!found.length) {
          var none = entries[tab].length ? "noMatches" : "empty" + spec.cmd + "s";
          list.appendChild(el("p", "empty", MB.t("settings.autofill." + none)));
        }
        toolbar.hidden = !entries[tab].length && state.isPrivate;
        add.disabled = state.isPrivate;
      }

      var fragment = document.createDocumentFragment();
      fragment.appendChild(toolbar);
      fragment.appendChild(form);
      fragment.appendChild(list);
      MB.applyI18n(fragment);
      pane.insertBefore(fragment, pane.firstChild);
      return { render: renderList, closeForm: closeForm };
    }

    /// The tab of the passwords and the one with these switches are always there.
    function showTabs() {
      Array.prototype.forEach.call($("vault-subtabs").children, function (tab) {
        tab.hidden = config.autofill[tab.dataset.tab + "Enabled"] === false && tab.dataset.tab !== "passwords";
      });
    }

    ["payments", "contacts", "documents"].forEach(function (tab) {
      AFTER_CHANGE["autofill." + tab + "Enabled"] = showTabs;
    });

    function render() {
      showTabs();
      $("vault-private-notice").hidden = !state.isPrivate;
      ["vp-import-csv", "vp-export-csv", "vp-clear-all", "vault-wipe-all"].forEach(function (id) {
        $(id).disabled = state.isPrivate;
      });
      if (!entries.passwords.length) $("vp-export-csv").disabled = $("vp-clear-all").disabled = true;
      Array.prototype.forEach.call($("autofill-clipboard-clear").options, function (option) {
        option.textContent = option.value === "0"
          ? MB.t("settings.autofill.clipboardNever")
          : MB.t("settings.autofill.clipboardSecs", { n: option.value });
      });
      VAULT_TABS.forEach(function (tab) {
        var count = counts[tab] != null ? counts[tab] : entries[tab].length;
        setText($("vault-count-" + tab), count ? String(count) : "");
        if (panes[tab]) panes[tab].render();
      });
    }

    bindTabs($("vault-subtabs"), function (selected) {
      if (VAULT[selected] && !panes[selected]) {
        panes[selected] = buildPane(selected);
        panes[selected].render();
      }
      VAULT_TABS.concat("rules").forEach(function (tab) { $("vault-pane-" + tab).hidden = tab !== selected; });
    });

    onClick("vault-open-dedicated", function () { MB.send({ cmd: "openPage", page: "passwords" }); });
    pickFile("vp-import-csv", "vp-import-csv-file", function (file) {
      MB.readFile(file, function (csv) { MB.send({ cmd: "vaultImportPasswordsCsv", csv: csv }); }, vaultImportFailed);
    });
    onClick("vp-export-csv", function () {
      MB.confirm({
        safe: true,
        title: MB.t("modal.exportPasswordsTitle"),
        desc: MB.t("settings.autofill.exportCsvWarning"),
        ack: MB.t("modal.exportPasswordsAck"),
        confirmLabel: MB.t("modal.exportPasswords"),
        onConfirm: function () { MB.send({ cmd: "vaultExportPasswordsCsv" }); },
      });
    });
    onClick("vp-clear-all", function () {
      MB.confirm({
        title: MB.t("modal.deletePasswordsTitle"),
        desc: MB.t("modal.deletePasswordsDesc"),
        word: MB.t("modal.confirmWordDelete"),
        confirmLabel: MB.t("modal.deletePasswords"),
        onConfirm: function () { MB.send({ cmd: "vaultClearPasswords", confirm: "DELETE" }); },
      });
    });
    onClick("vault-wipe-all", function () {
      MB.confirm({
        title: MB.t("modal.eraseVaultTitle"),
        desc: MB.t("modal.eraseVaultDesc"),
        word: MB.t("modal.confirmWordReset"),
        confirmLabel: MB.t("modal.eraseVault"),
        onConfirm: function () { MB.send({ cmd: "vaultWipeAll", confirm: "RESET" }); },
      });
    });

    function setEntries(source) {
      VAULT_TABS.forEach(function (tab) { entries[tab] = Array.isArray(source[tab]) ? source[tab] : []; });
    }

    handlers.vaultData = function (msg) {
      if (typeof msg.isPrivate === "boolean") state.isPrivate = msg.isPrivate;
      if (msg.ok) {
        setEntries(msg);
        counts = msg.counts || {};
        if (msg.damaged) toast(MB.t("passwords.someDamaged"));
      } else {
        requested = false;
        toast(msg.error || MB.t("settings.autofill.actionFailed"));
      }
      render();
    };
    handlers.vaultSaved = function (msg) {
      if (!msg.ok) {
        toast(msg.error || MB.t("settings.autofill.actionFailed"));
        return;
      }
      var tab = vaultTabFor(msg.kind);
      counts = msg.counts || counts;
      if (tab && msg.entry) {
        var at = entries[tab].findIndex(function (item) { return item.id === msg.entry.id; });
        if (at === -1) entries[tab].unshift(msg.entry);
        else entries[tab][at] = msg.entry;
        if (panes[tab]) panes[tab].closeForm();
      }
      render();
      toast(MB.t("settings.saved"));
    };
    handlers.vaultDeleted = function (msg) {
      if (!msg.ok) {
        toast(MB.t("settings.autofill.actionFailed"));
        return;
      }
      var tab = vaultTabFor(msg.kind);
      counts = msg.counts || counts;
      if (tab) entries[tab] = entries[tab].filter(function (item) { return item.id !== msg.id; });
      render();
      toast(MB.t("settings.autofill.deleted"));
    };
    handlers.vaultCleared = function (msg) {
      if (msg.ok) {
        entries.passwords = [];
        counts = msg.counts || counts;
        render();
      }
      toast(MB.t(msg.ok ? "settings.autofill.passwordsDeleted" : "settings.autofill.actionFailed"));
    };
    handlers.vaultWiped = function (msg) {
      if (msg.ok) {
        setEntries({});
        counts = msg.counts || {};
        render();
      }
      toast(MB.t(msg.ok ? "settings.autofill.vaultErased" : "settings.autofill.actionFailed"));
    };
    function vaultImportFailed(error) {
      toast(MB.t("settings.migration.importFailed", { error: error || "" }));
    }
    handlers.vaultImportResult = function (msg) {
      if (!msg.ok) {
        vaultImportFailed(msg.error);
        return;
      }
      toast(MB.t("settings.autofill.csvImported", { added: msg.imported || 0, skipped: msg.skipped || 0 }));
      MB.send({ cmd: "vaultList" });
    };
    handlers.vaultExportResult = function (msg) {
      toast(msg.ok
        ? MB.t(msg.marked ? "settings.autofill.csvExportedMarked" : "settings.autofill.csvExported", { path: msg.path || "", count: msg.marked || 0 })
        : MB.t("settings.migration.exportFailed", { error: msg.error || "" }));
    };
    handlers.secretCopied = function (msg) {
      toast(MB.t(msg.ok ? "settings.autofill.copied" : "settings.autofill.actionFailed"));
    };

    return {
      render: render,
      show: function () {
        if (!requested) MB.send({ cmd: "vaultList" });
        requested = true;
      },
    };
  };

  // ------------------------------------------------------------------
  // 10. Downloads
  // ------------------------------------------------------------------

  SECTIONS.downloads = function () {
    var folder = $("download-folder");
    var invalid = false;

    function isAbsolutePath(p) {
      return /^\//.test(p) || /^[A-Za-z]:[\\/]/.test(p) || /^\\\\[^\\]/.test(p);
    }

    function renderFolderHint() {
      setInvalid(folder, invalid);
      $("folder-hint").classList.toggle("error", invalid);
      setText($("folder-hint"), MB.t(invalid ? "settings.downloads.folderInvalid" : "settings.downloads.folderHint"));
    }

    function commitFolder() {
      if (!config) return;
      var value = folder.value.trim();
      invalid = !!value && !isAbsolutePath(value);
      renderFolderHint();
      if (invalid || (config.downloads.folder || "") === value) return;
      config.downloads.folder = value;
      save();
    }

    folder.addEventListener("change", commitFolder);
    onEnter(folder, commitFolder);
    folder.addEventListener("input", function () {
      invalid = false;
      renderFolderHint();
    });
    onClick("pick-download-folder", function () { MB.send({ cmd: "pickDownloadFolder" }); });
    onClick("reset-download-folder", function () {
      if (!config) return;
      folder.value = config.downloads.folder = "";
      invalid = false;
      renderFolderHint();
      save();
    });

    onClick("open-downloads-page", function () { MB.send({ cmd: "openPage", page: "downloads" }); });
    onClick("clear-downloads-history", function () {
      MB.confirm({
        title: MB.t("modal.clearDownloadsTitle"),
        desc: MB.t("modal.clearDownloadsDesc"),
        ack: MB.t("modal.clearAcknowledge"),
        confirmLabel: MB.t("modal.clearDownloads"),
        onConfirm: function () {
          MB.send({ cmd: "clearDownloads" });
          toast(MB.t("settings.downloads.historyCleared"));
        },
      });
    });

    return {
      render: function () {
        if (document.activeElement !== folder) folder.value = config.downloads.folder || "";
        folder.placeholder = state.defaultDownloadFolder;
        renderFolderHint();
      },
    };
  };

  // ------------------------------------------------------------------
  // 11. Extensions
  // ------------------------------------------------------------------

  SECTIONS.extensions = function () {
    var known = null; // what Rust said last
    var open = null; // the one whose rights are shown
    var pins = new Map(), shape = "";

    function act(what, id) { MB.send({ cmd: "extension", act: what, id: id || "", mark: "" }); }
    function mb(n) { return { mb: n < 1 ? "< 1" : Math.round(n) }; }

    function buildRow(e) {
      var row = el("div", "setting extension");
      row.classList.toggle("off", !e.enabled);
      var text = el("div", "text");
      text.appendChild(el("div", "label", e.name));
      var facts = [
        MB.t("extensions.version", { version: e.version }),
        MB.t("extensions.from." + e.source),
        MB.t("settings.extensions.disk", mb(e.bytes / 1e6)),
      ];
      if (e.memory != null) facts.push(MB.t("settings.extensions.memory", mb(e.memory)));
      text.appendChild(el("div", "hint", facts.join(" · ")));
      if (e.failed) text.appendChild(el("div", "hint warn", MB.t("extensions.refused")));
      if (e.hasNewTab && e.enabled) text.appendChild(choice(e, "newTab", e.newTab));
      if (e.hasSide && e.enabled) text.appendChild(choice(e, "side", e.side));
      if (e.asks) {
        text.appendChild(button("text-btn", MB.t("extensions.reviewUpdate", { name: e.name }), MB.single(function () {
          act("review", e.id);
        })));
      }
      if (open === e.id) {
        text.appendChild(rights(e.may));
        if (e.lacks.length) {
          var lacks = el("div", "hint granted", MB.t("extensions.lack"));
          lacks.appendChild(rights(e.lacks.map(function (what) { return { text: what, names: [] }; }), "lacks"));
          text.appendChild(lacks);
        }
        if (e.granted.length) text.appendChild(granted(e));
      }

      var tools = el("div", "row-tools");
      var what = iconButton("info", "settings.extensions.what", function () {
        open = open === e.id ? null : e.id;
        render();
      });
      what.setAttribute("aria-expanded", String(open === e.id));
      tools.appendChild(what);
      if (e.enabled) {
        var pin = button("row-action");
        pin.appendChild(icon("pin"));
        pins.set(e.id, MB.pinButton(pin, e.name, e.pinned, function (on) {
          MB.send({ cmd: "extension", act: "pin", id: e.id, mark: on ? "on" : "off" });
        }));
        tools.appendChild(pin);
        if (e.options && known.runs) {
          tools.appendChild(iconButton("edit", "settings.extensions.options", function () { act("options", e.id); }));
        }
      }
      tools.appendChild(iconButton("remove", "settings.extensions.remove", function () {
        MB.confirm({
          title: MB.t("settings.extensions.removeTitle", { name: e.name }),
          desc: MB.t("settings.extensions.removeDesc"),
          confirmLabel: MB.t("settings.extensions.remove"),
          onConfirm: function () { act("remove", e.id); },
        });
      }));
      var toggle = el("input", "switch");
      toggle.type = "checkbox";
      toggle.checked = e.enabled;
      toggle.setAttribute("aria-label", e.name);
      toggle.addEventListener("change", function () { act(toggle.checked ? "enable" : "disable", e.id); });
      tools.appendChild(toggle);

      var picture = e.icon ? new Image() : icon("puzzle");
      if (e.icon) {
        picture.alt = "";
        picture.src = e.icon;
      }
      row.append(picture, text, tools);
      return row;
    }

    // Its page for new tabs is used only when the person turns it on here.
    // Something of its own that costs memory: off until the person turns it on, with the cost beside it.
    function choice(e, act, on) {
      var row = el("label", "extension-choice"), text = el("span", "", MB.t("settings.extensions." + act));
      var box = el("input", "switch");
      box.type = "checkbox";
      box.checked = on;
      box.addEventListener("change", function () {
        MB.send({ cmd: "extension", act: act, id: e.id, mark: box.checked ? "on" : "off" });
      });
      row.append(box, text, el("span", "hint", MB.t("settings.extensions." + act + "Hint")));
      return row;
    }

    // What the person allowed later, each with a way back.
    function granted(e) {
      var box = el("div", "hint granted", MB.t("settings.extensions.granted"));
      e.granted.forEach(function (given) {
        var row = el("div", "granted-row"), text = rights(given.may);
        text.id = "granted-" + box.childElementCount;
        var back = button("text-btn", MB.t("settings.extensions.takeBack"), MB.single(function () {
          MB.send({ cmd: "extension", act: "takeBack", id: e.id, mark: given.right });
        }));
        back.setAttribute("aria-describedby", text.id);
        row.append(text, back);
        box.appendChild(row);
      });
      return box;
    }

    function rights(lines, kind) {
      if (!lines.length) return el("div", "hint", MB.t("extensions.canNothing"));
      var list = el("ul", "hint rights");
      lines.forEach(function (line) {
        var names = line.names.join(", ") + (line.more ? " " + MB.plural("extensions.namesMore", line.more) : "");
        list.appendChild(el("li", "", MB.t("extensions." + (kind || "may") + "." + line.text) + (names ? " " + names : "")));
      });
      return list;
    }

    function render() {
      if (!known) return; // a private window is told nothing
      $("extension-group").hidden = false;
      var list = $("extension-list");
      pins.clear();
      list.replaceChildren.apply(list, known.items.map(buildRow));
      if (!known.items.length) list.appendChild(el("p", "empty", MB.t("settings.extensions.empty")));
      $("extensions-wait").hidden = !known.waits;
      $("extensions-wait-private").hidden = !known.privateWindows;
      $("extensions-wait-downloads").hidden = !known.downloads;
      var all = known.memory;
      setStatus($("extensions-memory"), all == null || !known.items.length ? "" : MB.t("settings.extensions.memoryAll", { mb: Math.round(all) }));
      $("extension-updates").hidden = !known.items.some(function (e) { return e.source !== "own"; });
      $("extension-update").disabled = known.checking;
      var said = known.checking ? "checking" : known.result;
      setStatus($("extension-update-result"), said ? MB.t("settings.extensions." + said) : "", said === "noAnswer" ? "error" : "");
    }

    // Not a link: only the top bar may send a page somewhere, so the store is asked for by name.
    onClick("chrome-store", MB.single(function () { act("chromeStore"); }));
    onClick("edge-store", MB.single(function () { act("edgeStore"); }));
    onClick("extension-file", MB.single(function () { act("getFile"); }));
    onClick("extension-folder", MB.single(function () { act("getFolder"); }));
    onClick("extension-update", MB.single(function () { act("update"); }));
    onClick("extensions-restart", MB.single(function () { act("restart"); }));

    var updateWait = MB.steady();
    handlers.extensions = function (msg) {
      settle(updateWait, msg.extensions && msg.extensions.checking, function () {
        known = msg.extensions;
        var next = MB.extensionsShape(known);
        // Only pins changed: every row stays, with the focus that it has.
        if (shape === next) known.items.forEach(function (e) { if (pins.has(e.id)) pins.get(e.id)(e.pinned); });
        else render();
        shape = next;
      });
    };

    return { render: render, show: function () { act("measure"); } };
  };

  // ------------------------------------------------------------------
  // 12. Site scripts & styles
  // ------------------------------------------------------------------

  SECTIONS.userscripts = function () {
    var rules = [];
    var editing = null; // the rule being edited; null for a new one
    var editor = $("script-editor");
    var nameInput = $("rule-name");
    var patternInput = $("rule-pattern");

    function openEditor(rule) {
      editing = rule;
      nameInput.value = rule ? rule.name || "" : "";
      patternInput.value = rule ? rule.pattern || "" : "";
      $("rule-css").value = rule ? rule.css || "" : "";
      $("rule-js").value = rule ? rule.js || "" : "";
      setInvalid(patternInput, false);
      editor.hidden = false;
      nameInput.focus();
    }

    function closeEditor() {
      editing = null;
      editor.hidden = true;
    }

    function saveRules() {
      MB.send({ cmd: "saveUserscripts", rules: rules });
      toast(MB.t("settings.saved"));
    }

    function buildRow(rule) {
      var name = rule.name || rule.pattern;
      var row = el("div", "setting");
      var text = el("div", "text");
      text.appendChild(el("div", "label", name));
      text.appendChild(el("div", "hint code", rule.pattern));
      var tools = el("div", "row-tools");
      tools.appendChild(iconButton("edit", "settings.scripts.edit", function () { openEditor(rule); }));
      tools.appendChild(iconButton("remove", "settings.scripts.delete", function () {
        MB.confirm({
          title: MB.t("modal.deleteItemTitle", { name: name }),
          desc: MB.t("modal.deleteRuleDesc"),
          confirmLabel: MB.t("modal.delete"),
          onConfirm: function () {
            rules = rules.filter(function (r) { return r !== rule; });
            if (editing === rule) closeEditor();
            render();
            saveRules();
          },
        });
      }));
      var toggle = el("input", "switch");
      toggle.type = "checkbox";
      toggle.checked = !!rule.enabled;
      toggle.setAttribute("aria-label", name);
      row.classList.toggle("off", !rule.enabled);
      toggle.addEventListener("change", function () {
        rule.enabled = toggle.checked;
        row.classList.toggle("off", !rule.enabled);
        saveRules();
      });
      tools.appendChild(toggle);
      row.appendChild(text);
      row.appendChild(tools);
      return row;
    }

    function render() {
      var list = $("script-list");
      list.textContent = "";
      $("scripts-private-notice").hidden = !state.isPrivate;
      $("add-script").disabled = !!state.isPrivate;
      list.hidden = !!state.isPrivate;
      if (state.isPrivate) {
        closeEditor();
        return;
      }
      rules.forEach(function (rule) { list.appendChild(buildRow(rule)); });
      if (!rules.length) list.appendChild(el("p", "empty", MB.t("settings.scripts.empty")));
    }

    onClick("add-script", function () { openEditor(null); });
    onClick("rule-cancel", closeEditor);
    patternInput.addEventListener("input", function () { setInvalid(patternInput, false); });
    onClick("rule-save", function () {
      var pattern = patternInput.value.trim();
      if (!pattern) {
        setInvalid(patternInput, true);
        patternInput.focus();
        return;
      }
      var rule = {
        id: (editing && editing.id) || "rule-" + Date.now(),
        name: nameInput.value.trim() || pattern,
        pattern: pattern,
        enabled: editing ? !!editing.enabled : true,
        css: $("rule-css").value,
        js: $("rule-js").value,
      };
      var at = rules.indexOf(editing);
      if (at === -1) rules.push(rule);
      else rules[at] = rule;
      closeEditor();
      render();
      saveRules();
    });

    handlers.userscripts = function (msg) {
      rules = Array.isArray(msg.rules) ? msg.rules : [];
      if (msg.private) toast(MB.t("settings.scripts.privateNotice"));
      render();
    };

    return { render: render, show: function () { MB.send({ cmd: "getUserscripts" }); } };
  };

  // ------------------------------------------------------------------
  // 13. Import & export
  // ------------------------------------------------------------------

  SECTIONS.migration = function () {
    var browsers = [];
    var selectedId = "";
    var scanning = false; // the question is on its way
    var saysScanning = false; // and it takes so long that the page says so
    var scanned = false;
    var preview = null;
    var previewWarning = "";
    var saysLoading = false;
    var importing = false;
    var scanWait = MB.steady(), previewWait = MB.steady(), importWait = MB.steady();
    var pendingFile = null; // "html" | "json"
    var undoArmed = null;

    var impBookmarks = $("imp-bookmarks");
    var impFolders = $("imp-preserve-folders");
    var impHistory = $("imp-history");
    var impQuickLinks = $("imp-quicklinks");
    var impEngines = $("imp-search-engines");
    var impTabs = $("imp-tabs");
    var historyRange = $("imp-history-range");
    var kinds = [impBookmarks, impHistory, impQuickLinks, impEngines, impTabs];

    document.querySelector('input[name="imp-dup"][value="skip"]').checked = true;
    bindTabs($("migration-tabs"), function (tab) {
      $("mig-pane-browsers").hidden = tab !== "browsers";
      $("mig-pane-files").hidden = tab !== "files";
    });

    function chosen(box) {
      return box.checked && !box.disabled;
    }

    function setStep(step) {
      [1, 2, 3].forEach(function (n) {
        $("wiz-step-" + n).hidden = n !== step;
        var item = $("wiz-step-ind-" + n);
        item.classList.toggle("done", n < step);
        if (n === step) item.setAttribute("aria-current", "step");
        else item.removeAttribute("aria-current");
      });
    }
    setStep(1);

    // Undo the last import: the button asks for a second click
    onClick("undo-import-btn", function () {
      var batch = state.latestImportBatch;
      if (undoArmed) {
        clearTimeout(undoArmed);
        undoArmed = null;
        MB.send({ cmd: "undoImportBatch", batchId: batch.id });
      } else {
        undoArmed = setTimeout(function () {
          undoArmed = null;
          renderUndo();
        }, 4500);
      }
      renderUndo();
    });

    function renderUndo() {
      var batch = state.latestImportBatch;
      $("undo-import-bar").hidden = !batch || !batch.id;
      if (!batch || !batch.id) return;
      setText($("undo-import-name"), MB.t("settings.migration.lastImport", { name: batch.sourceName || "" }));
      setText($("undo-import-text"), MB.t("settings.migration.previewSummary", {
        bookmarks: batch.bookmarksCount || 0,
        folders: batch.foldersCount || 0,
        history: batch.historyCount || 0,
      }));
      // Links, search engines or tabs alone: three times zero would say that nothing came.
      $("undo-import-text").hidden = !(batch.bookmarksCount || batch.foldersCount || batch.historyCount);
      setText($("undo-import-btn"), MB.t(undoArmed ? "settings.migration.undoConfirm" : "settings.migration.undoLast"));
      $("undo-import-btn").classList.toggle("confirm", !!undoArmed);
    }

    // Step 1: pick a browser profile
    function selected() {
      return browsers.filter(function (b) { return b.id === selectedId; })[0] || null;
    }

    function scan() {
      if (scanning) return;
      scanned = scanning = true;
      scanWait.wait(function () {
        saysScanning = true;
        renderBrowsers();
      });
      MB.send({ cmd: "detectBrowsers" });
    }
    onClick("scan-browsers", scan);

    $("browser-cards").addEventListener("change", function (e) {
      selectedId = e.target.value;
      requestPreview();
    });

    function renderBrowsers() {
      var list = $("browser-cards");
      list.textContent = "";
      browsers.forEach(function (b) {
        var row = choiceRow("imp-browser", b.id, "", "");
        row.querySelector(".label").textContent = b.name || b.id;
        if (b.profileName) row.querySelector(".text").appendChild(el("span", "hint", b.profileName));
        row.firstChild.checked = b.id === selectedId;
        list.appendChild(row);
      });
      list.hidden = !browsers.length;
      setText($("browsers-hint"), saysScanning
        ? MB.t("settings.migration.detecting")
        : scanned && !scanning && !browsers.length ? MB.t("settings.migration.noBrowsers") : "");
      $("scan-browsers").disabled = saysScanning;
      $("wiz-next-1").disabled = saysScanning || !selected();
    }

    handlers.browsers = function (msg) {
      scanWait.done(function () {
        scanning = saysScanning = false;
        browsers = Array.isArray(msg.browsers) ? msg.browsers : [];
        if (!selected()) {
          selectedId = browsers.length ? browsers[0].id : "";
          preview = null;
        }
        renderBrowsers();
      });
    };

    onClick("wiz-next-1", function () {
      if (!selected()) return;
      setStep(2);
      if (!preview || preview.browserId !== selectedId || previewWarning) requestPreview();
      else renderPreview();
    });
    onClick("wiz-back-2", function () { setStep(1); });
    onClick("wiz-restart", function () { setStep(1); });

    // Step 2: pick what to bring over
    function requestPreview() {
      if (preview && preview.browserId !== selectedId) preview = null;
      previewWait.wait(function () {
        saysLoading = true;
        preview = null;
        renderPreview();
      });
      renderPreview();
      MB.send({ cmd: "previewBrowser", browserId: selectedId, historyRange: historyRange.value });
    }
    historyRange.addEventListener("change", function () { if (selected()) requestPreview(); });

    handlers.browserPreview = function (msg) {
      // The answer about what was chosen before can come last.
      if (msg.preview.browserId !== selectedId || msg.preview.historyRange !== historyRange.value) return;
      previewWait.done(function () {
        saysLoading = false;
        preview = msg.preview;
        previewWarning = msg.warning || "";
        renderPreview();
      });
    };

    function renderPreview() {
      var b = selected();
      if (!b) return;
      setText($("wiz-selected-name"), b.profileName && b.profileName !== b.name ? b.name + " (" + b.profileName + ")" : b.name);
      var engineName = preview && preview.detectedDefaultSearch && preview.detectedDefaultSearch.name;
      if (preview && previewWarning) setStatus($("wiz-preview-hint"), previewWarning, "error");
      else setStatus($("wiz-preview-hint"), saysLoading
        ? MB.t("settings.migration.previewLoading")
        : engineName ? MB.t("settings.migration.previewEngine", { name: engineName }) : "");
      $("wiz-preview-hint").hidden = false; // its place stays
      $("import-kinds").querySelectorAll("[data-count]").forEach(function (node) {
        setText(node, preview ? (preview[node.dataset.count] || 0).toLocaleString(MB.meta.language || undefined) : "");
      });

      // Offer only what the profile has, and keep at least one kind ticked.
      var bookmarks = b.hasBookmarks !== false && (!preview || preview.bookmarksCount > 0 || preview.foldersCount > 0);
      var history = b.hasHistory !== false && (!preview || preview.historyCount > 0);
      [
        bookmarks,
        history,
        preview ? preview.quickLinksCount > 0 : b.hasTopSites !== false || bookmarks || history,
        preview ? preview.searchEnginesCount > 0 : !!b.hasSearchEngines,
        !preview || preview.tabsCount > 0,
      ].forEach(function (available, i) {
        kinds[i].disabled = !available;
        if (!available) kinds[i].checked = false;
      });
      if (!kinds.some(chosen)) {
        var first = kinds.filter(function (box) { return !box.disabled; })[0];
        if (first) first.checked = true;
      }
      renderImportButton();
    }

    function renderImportButton() {
      impFolders.disabled = !chosen(impBookmarks);
      $("import-browser").disabled = importing || !selected() || !kinds.some(chosen);
    }
    $("import-kinds").addEventListener("change", renderImportButton);

    // Step 3: progress, then the result
    function showProgress(percent) {
      var pct = clamp(percent, 0, 100);
      setText($("wiz-progress-pct"), MB.percent(pct));
      $("wiz-progress-bar").style.transform = "scaleX(" + pct / 100 + ")";
    }
    handlers.importProgress = function (msg) { showProgress(msg.percent); };

    onClick("import-browser", function () {
      if (!selected() || importing) return;
      pendingFile = null;
      importing = true;
      renderImportButton();
      showProgress(5);
      importWait.wait(function () {
        setStep(3);
        $("wiz-progress-area").hidden = false;
        $("wiz-result-area").hidden = true;
      });
      MB.send({
        cmd: "importFromBrowser",
        browserId: selectedId,
        bookmarks: chosen(impBookmarks),
        preserveFolders: chosen(impFolders),
        history: chosen(impHistory),
        historyRange: historyRange.value,
        quickLinks: chosen(impQuickLinks),
        searchEngines: chosen(impEngines),
        tabs: chosen(impTabs),
        duplicatePolicy: document.querySelector('input[name="imp-dup"]:checked').value,
      });
    });

    function showResult(text, tone, rows) {
      setStep(3);
      $("wiz-progress-area").hidden = true;
      $("wiz-result-area").hidden = false;
      setStatus($("import-status"), text, tone);
      var list = $("wiz-result-grid");
      list.textContent = "";
      rows.forEach(function (row) {
        var line = el("div");
        line.appendChild(el("dt", "", MB.t("settings.migration." + row[0])));
        line.appendChild(el("dd", "", row[1].toLocaleString(MB.meta.language || undefined)));
        list.appendChild(line);
      });
      list.hidden = !rows.length;
    }

    function pick(first, second) {
      return first != null ? first : second || 0;
    }

    function handleImport(msg) {
      var kind = msg.kind || pendingFile;
      pendingFile = null;
      importing = false;
      renderImportButton();
      if (msg.latestImportBatch) {
        state.latestImportBatch = msg.latestImportBatch;
        renderUndo();
      }

      var fromFile = kind === "html" || kind === "json" || kind === "portable";
      if (msg.ok === false) {
        var failed = MB.t("settings.migration.importFailed", { error: msg.error || "" });
        if (fromFile) {
          setStatus($("files-status"), failed, "error");
          toast(failed);
        } else showResult(failed, "error", []);
        return;
      }
      if (kind === "html") {
        var imported = MB.t("settings.migration.htmlImported", { count: pick(msg.bookmarksImported, msg.count) });
        if (msg.bookmarksSkipped) imported += " " + MB.t("settings.migration.duplicatesSkipped") + ": " + msg.bookmarksSkipped + ".";
        setStatus($("files-status"), imported, "ok");
        return;
      }
      if (fromFile) {
        var done = MB.t("settings.migration.jsonImported");
        if (msg.scripts) done += " " + MB.plural("settings.importPreview.scriptsAdded", msg.scripts);
        setStatus($("files-status"), done, "ok");
        MB.send({ cmd: "getState" });
        MB.send({ cmd: "getUserscripts" });
        return;
      }
      showResult(msg.warning || (msg.workspace ? MB.t("settings.migration.tabsIn", { name: msg.workspace }) : ""), msg.warning ? "error" : "ok", [
        ["importBookmarks", pick(msg.bookmarksImported, msg.bookmarksAdded)],
        ["foldersAdded", msg.foldersAdded || 0],
        ["importHistory", pick(msg.historyImported, msg.historyAdded)],
        ["importQuickLinks", msg.quickLinksAdded || 0],
        ["searchEnginesFound", msg.searchEnginesFound || 0],
        ["importTabs", msg.tabsAdded || 0],
        ["duplicatesSkipped", pick(msg.bookmarksSkipped, msg.duplicatesSkipped)],
      ]);
    }
    handlers.importResult = function (msg) {
      importWait.done(function () { handleImport(msg); });
    };
    handlers.portableImported = function (msg) { handleImport(Object.assign({ kind: "json" }, msg)); };
    handlers.importUndone = function () {
      state.latestImportBatch = null;
      renderUndo();
      toast(MB.t("settings.migration.undoDone"));
    };

    // Files
    function fileFailed(error) {
      handleImport({ kind: "html", ok: false, error: error });
    }
    function importHtml(file) {
      MB.readFile(file, function (text) {
        pendingFile = "html";
        MB.send({ cmd: "importBookmarksHtml", html: text });
      }, fileFailed);
    }
    function importJson(file) {
      MB.readFile(file, function (text) {
        pendingFile = "json";
        MB.send({ cmd: "previewImport", json: text, whole: true });
      }, fileFailed);
    }
    function importAnyFile(file) {
      if (/\.json$/i.test(file.name)) importJson(file);
      else if (/\.html?$/i.test(file.name)) importHtml(file);
      else setStatus($("files-status"), MB.t("settings.migration.wrongFile"), "error");
    }

    pickFile("mig-dropzone", "mig-drop-file", importAnyFile);
    pickFile("import-html", "import-html-file", importHtml);
    pickFile("import-json", "import-json-file", importJson);
    onClick("export-html", function () { MB.send({ cmd: "exportBookmarksHtml" }); });
    onClick("export-json", function () { MB.send({ cmd: "exportPortableConfig" }); });
    handlers.exportResult = function (msg) {
      setStatus(
        $("files-status"),
        msg.ok ? MB.t("settings.migration.fileSaved", { path: msg.path || "" }) : MB.t("settings.migration.exportFailed", { error: msg.error || "" }),
        msg.ok ? "ok" : "error"
      );
    };

    var dropzone = $("mig-dropzone");
    dropzone.addEventListener("keydown", function (e) {
      if (e.target === dropzone && (e.key === "Enter" || e.key === " ")) {
        e.preventDefault();
        $("mig-drop-file").click();
      }
    });
    ["dragenter", "dragover", "dragleave", "drop"].forEach(function (type) {
      dropzone.addEventListener(type, function (e) {
        e.preventDefault();
        dropzone.classList.toggle("dragover", type === "dragenter" || type === "dragover");
        var file = type === "drop" && e.dataTransfer && e.dataTransfer.files[0];
        if (file) importAnyFile(file);
      });
    });

    if (!MB.meta.fromStore && !MB.meta.otherProfile) onClick("btn-open-uninstall-data", openUninstallDialog);

    return {
      render: function () {
        renderUndo();
        renderBrowsers();
        renderPreview();
      },
      show: function () {
        MB.send({ cmd: "getLatestImportBatch" });
        if (!scanned) scan();
      },
    };
  };

  handlers.latestImportBatch = function (msg) {
    state.latestImportBatch = msg.batch || null;
    rerender("migration");
  };

  // ------------------------------------------------------------------
  // 13. About & updates
  // ------------------------------------------------------------------

  SECTIONS.about = function () {
    var renderLanguage = bindLanguage($("language"));

    $("about-version").textContent = (MB.meta.displayVersion || MB.meta.version || "") + (MB.meta.build ? " · " + MB.meta.build : "");
    $("about-version").title = MB.meta.version || "";
    $("about-repo").textContent = (MB.meta.repository || "").replace(/^https?:\/\//, "");
    $("about-repo").href = MB.meta.repository || "#";
    $("support-link").href = MB.meta.support || "#";

    onClick("reset", function () {
      MB.confirm({
        title: MB.t("modal.dangerTitleReset"),
        desc: MB.t("modal.dangerDescReset"),
        word: MB.t("modal.confirmWordReset"),
        confirmLabel: MB.t("modal.resetSettings"),
        onConfirm: function () {
          MB.send({ cmd: "resetConfig" });
          toast(MB.t("settings.about.resetDone"));
        },
      });
    });
    // The Store updates and removes its own copy, and the main profile that of all.
    if (MB.meta.fromStore || MB.meta.otherProfile) return { render: renderLanguage };

    var channel = $("update-channel");
    onClick("btn-open-uninstall", openUninstallDialog);
    onClick("check-updates", function () { MB.send({ cmd: "checkForUpdates" }); });
    channel.addEventListener("change", function () {
      if (!config) return;
      config.updates.channel = channel.value;
      MB.send({ cmd: "checkUpdatesChannel", channel: channel.value });
    });
    onClick("update-install", function () { MB.send({ cmd: "installUpdate" }); });
    onClick("update-github", openRelease);
    onClick("update-full-notes", openRelease);
    onClick("update-skip", function () {
      MB.send({ cmd: "skipUpdateVersion", version: update.available.version });
      toast(MB.t("settings.saved"));
    });
    function openRelease() { MB.send({ cmd: "openUpdateRelease" }); }

    // What the bar says while an update is being installed.
    var STEPS = { downloading: "updateDownloading", verifying: "updateVerifying", installing: "updateInstalling", restarting: "updateRestarting" };

    function statusText(stage, found) {
      var current = { version: MB.meta.displayVersion || MB.meta.version || "" };
      if (stage === "checking") return MB.t("settings.about.checkingUpdates");
      if (stage === "checkFailed") return MB.t(update.errorKey);
      if (found) return MB.t("settings.about.updateReady", { name: found.name });
      return MB.t(stage === "upToDate" ? "settings.about.updateUpToDateVersion" : "about.version", current);
    }

    // Everything comes from the text of a release: it only enters the page as text nodes.
    function renderNotes(found) {
      setText($("update-summary"), found.summary || "");
      $("update-summary").hidden = !found.summary;
      var list = $("update-highlights");
      list.hidden = !found.highlights.length;
      if (list.dataset.version === found.version) return;
      list.dataset.version = found.version;
      list.replaceChildren.apply(list, found.highlights.map(function (h) {
        var item = el("li");
        var ends = /[.!?…]$/.test(h.title) || !h.text;
        if (h.title) item.append(el("strong", "", ends ? h.title : h.title + ":"), " ");
        item.append(h.text || "");
        return item;
      }));
    }

    function renderInstall(stage, found) {
      var step = STEPS[stage];
      $("update-progress").hidden = !step;
      if (step) {
        var percent = stage === "downloading" ? update.percent || 0 : 100;
        setText($("update-progress-label"), MB.t("settings.about." + step, { percent: percent }));
        $("update-progress-bar").style.transform = "scaleX(" + percent / 100 + ")";
      }

      var failed = stage === "installFailed";
      var message = failed ? MB.t(update.errorKey)
        : stage === "openedDisk" ? MB.t("settings.about.updateOpenedDisk")
        : stage === "askRestart" ? askRestart()
        : stage === "staged" ? MB.t("settings.about.updateStaged")
        : stage === "needsPermission" ? MB.t("settings.about.updateNeedsPermission")
        : "";
      setStatus($("update-message"), message, failed ? "error" : "");
      setText($("update-code"), failed ? MB.t("settings.about.updateErrorCode", { code: update.errorCode }) : "");
      $("update-code").hidden = !failed;
      setText($("update-command"), update.command || "");
      $("update-command").hidden = !update.command;

      var install = $("update-install");
      install.hidden = !found.canInstall;
      install.disabled = !!step;
      setText(install, MB.t("settings.about." + (stage === "askRestart" ? "updateRestartAnyway" : stage === "staged" ? "updateRestartNow" : failed ? "updateRetry" : "updateInstall")));
      $("update-github").classList.toggle("primary", !found.canInstall);
      $("update-skip").disabled = !!step;
    }

    // Without the checks there is nothing to install.
    function renderAutoInstall() {
      var off = !config.updates.autoCheck;
      $("auto-install").querySelector("input").disabled = off;
      $("auto-install").classList.toggle("off", off);
    }
    $("about").addEventListener("change", function (e) {
      if (config && e.target.dataset.bind === "updates.autoCheck") {
        config.updates.autoCheck = e.target.checked;
        renderAutoInstall();
      }
    });

    function askRestart() {
      var parts = [];
      if (update.downloads) parts.push(MB.t("settings.about.updateStopsDownloads"));
      if (update.privateWindows) parts.push(MB.t("settings.about.updateClosesPrivate"));
      return parts.join(" ");
    }

    function render() {
      var stage = update.stage;
      var found = update.available;
      var status = $("update-status");
      renderLanguage();
      renderAutoInstall();
      channel.value = update.channel || config.updates.channel || "stable";
      $("check-updates").disabled = stage === "checking" || stage in STEPS;
      status.classList.toggle("error", stage === "checkFailed");
      setText(status, statusText(stage, found));
      $("update-channel-name").hidden = !found || stage === "checking" || stage === "checkFailed";
      setText($("update-channel-name"), found ? found.channelName : "");
      $("update-details").hidden = !found;
      if (!found) return;
      renderNotes(found);
      renderInstall(stage, found);
    }

    return { render: render };
  };

  handlers.updateStatus = function (msg) {
    settle(updateWait, msg.stage === "checking", function () {
      update = msg;
      rerender("about");
    });
  };

  // ------------------------------------------------------------------
  // Navigation
  // ------------------------------------------------------------------

  function renderSection(id) {
    if (!config) return;
    renderControls($(id));
    mounted[id].render();
    lockPrivate($(id));
  }

  function mountSection(id) {
    if (mounted[id]) return;
    var section = $(id);
    var template = section.querySelector("template");
    template.replaceWith(template.content);
    expand(section);
    mounted[id] = SECTIONS[id]();
    MB.applyI18n(section);
  }

  function showSection() {
    var id = location.hash.slice(1);
    if (id === "search") setTimeout(focusSearch); // opened by a shortcut
    if (id === "scripts") id = "userscripts";
    if (!Object.prototype.hasOwnProperty.call(SECTIONS, id)) id = "appearance";
    if (id === activeSection) return;

    var previous = activeSection;
    activeSection = id;
    if (previous) {
      $(previous).hidden = true;
      $(previous).classList.remove("mb-section-enter");
      if (mounted[previous].hide) mounted[previous].hide();
    }
    mountSection(id);
    renderSection(id);
    $(id).hidden = false;
    window.scrollTo(0, 0);

    var root = document.documentElement.dataset;
    if (previous && root.motion !== "reduced" && root.energySaver !== "true") $(id).classList.add("mb-section-enter");

    document.querySelectorAll(".sidebar a").forEach(function (a) {
      if (a.hash === "#" + id) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    });
    if (mounted[id].show) mounted[id].show();
  }

  // Entrances play once: drop the class so later style changes can't replay it.
  document.addEventListener("animationend", function (e) {
    e.target.classList.remove("mb-section-enter", "mb-fade-enter", "mb-modal-enter");
  });
  window.addEventListener("hashchange", showSection);

  // ------------------------------------------------------------------
  // Search
  // ------------------------------------------------------------------

  var searchField = $("search");
  var searchList = $("search-results");
  var searchIndex = null;
  var searchFound = [];
  var searchAt = 0; // the result that Enter opens
  var MAX_RESULTS = 30;

  // What a closed section will show, or what an open one shows.
  function sectionRoot(id) {
    var section = $(id);
    var template = section.querySelector(":scope > template");
    return template ? template.content : section;
  }

  function buildSearchIndex() {
    return window.MBSettingsSearch.build(Object.keys(SECTIONS).map(function (id) {
      return { id: id, root: sectionRoot(id), title: searchName(id) };
    }), MB.t);
  }

  function renderSearch() {
    var query = searchField.value.trim();
    if (query && !searchIndex) searchIndex = buildSearchIndex();
    if (!query) searchIndex = null;
    searchFound = query ? window.MBSettingsSearch.find(searchIndex, query).slice(0, MAX_RESULTS) : [];

    searchList.textContent = "";
    searchFound.forEach(function (entry, i) {
      var row = button("search-result", null, function () { openResult(i); });
      row.id = "search-result-" + i;
      row.tabIndex = -1;
      row.setAttribute("role", "option");
      row.addEventListener("mousedown", function (e) { e.preventDefault(); }); // the field keeps the focus
      row.appendChild(el("span", "label", entry.title));
      if (entry.place !== -1) row.appendChild(el("span", "hint", searchName(entry.section)));
      searchList.appendChild(row);
    });
    searchList.hidden = !searchFound.length;
    $("sections").hidden = !!query;
    $("search-clear").hidden = !searchField.value;
    $("search-empty").hidden = !query || !!searchFound.length;
    setText($("search-empty"), query && !searchFound.length ? MB.t("settings.search.empty", { query: query }) : "");
    searchField.setAttribute("aria-expanded", String(!!searchFound.length));
    markResult(0);
  }

  function searchName(id) {
    return document.querySelector('#sections a[href="#' + id + '"]').textContent.trim();
  }

  function markResult(at) {
    searchAt = at;
    Array.prototype.forEach.call(searchList.children, function (row, i) {
      row.setAttribute("aria-selected", String(i === at));
      if (i === at && at) row.scrollIntoView({ block: "nearest" });
    });
    if (searchFound.length) searchField.setAttribute("aria-activedescendant", "search-result-" + at);
    else searchField.removeAttribute("aria-activedescendant");
  }

  function clearSearch() {
    searchField.value = "";
    renderSearch();
  }

  // Rows can sit in a tab that isn't open, or be hidden until another choice is made:
  // then the nearest thing on screen before them is shown.
  function onScreen(node, section) {
    var pane = node.closest("[role=tabpanel]");
    if (pane && pane.hidden) {
      section.querySelectorAll(".tab").forEach(function (tab) {
        if (pane.id.slice(pane.id.lastIndexOf("-") + 1) === tab.dataset.tab) tab.click();
      });
    }
    while (node !== section && !node.offsetParent) node = node.previousElementSibling || node.parentElement;
    return node;
  }

  function openResult(at) {
    var entry = searchFound[at];
    if (!entry) return;
    markResult(at);
    if (activeSection !== entry.section) {
      history.replaceState(null, "", "#" + entry.section);
      showSection();
    }
    var section = $(entry.section);
    var node = entry.place === -1 ? section : window.MBSettingsSearch.places(section)[entry.place];
    node = node ? onScreen(node, section) : section;
    if (node === section) return window.scrollTo(0, 0);

    var root = document.documentElement.dataset;
    var still = root.motion === "reduced" || root.energySaver === "true" || matchMedia("(prefers-reduced-motion: reduce)").matches;
    node.scrollIntoView({ block: "center", behavior: still ? "auto" : "smooth" });
    document.querySelectorAll(".found").forEach(function (old) { old.classList.remove("found"); });
    void node.offsetWidth; // starts again on the same row
    node.classList.add("found");
    clearTimeout(openResult.timer);
    openResult.timer = setTimeout(function () { node.classList.remove("found"); }, 2200);
  }

  searchField.addEventListener("input", renderSearch);
  onClick("search-clear", function () { clearSearch(); searchField.focus(); });
  searchField.addEventListener("keydown", function (e) {
    if (e.isComposing) return;
    var step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (step && searchFound.length) {
      e.preventDefault();
      markResult((searchAt + step + searchFound.length) % searchFound.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      openResult(searchAt);
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (searchField.value) clearSearch();
      else searchField.blur();
    }
  });

  function focusSearch() {
    if (MB.dialogOpen()) return;
    window.scrollTo(0, window.innerWidth > 720 ? window.scrollY : 0);
    searchField.focus();
    searchField.select();
  }

  document.addEventListener("keydown", function (e) {
    if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey) return;
    if (/^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) && !/^(checkbox|radio|range|color)$/.test(e.target.type)) return;
    e.preventDefault();
    focusSearch();
  });

  // Ctrl+F reaches Rust first, which sends it here instead of opening the find bar.
  handlers.focusSearch = focusSearch;

  // ------------------------------------------------------------------
  // Messages from Rust
  // ------------------------------------------------------------------

  window.mbOnLocaleChange = function () {
    document.title = MB.t("settings.title");
    MB.closeDialog();
    // What was said about a file or a past change was in the other language.
    ["files-status", "import-status"].forEach(function (id) { if ($(id)) setStatus($(id), ""); });
    if (saidLater) toast(MB.t("settings.saved"));
    else $("toast").classList.remove("show");
    saidLater = false;
    renderSection(activeSection);
    searchIndex = null;
    renderSearch();
  };

  handlers.locale = function (msg) {
    if (msg.strings) MB.setLocale(msg.strings, msg.meta || {});
  };

  handlers.state = function (msg) {
    // An edit that Rust doesn't know yet is newer than what it says.
    var knowsAll = saver.knowsAll(msg);
    if (!config || (knowsAll && !saveTimer)) config = msg.config;
    Object.keys(state).forEach(function (key) {
      if (msg[key] !== undefined) state[key] = msg[key];
    });
    if (msg.appearance) state.systemDark = msg.appearance.systemDark !== false;
    state.autostartEnabled = state.autostartEnabled && !state.autostartBlocked;
    if (msg.update) update = msg.update;

    MB.applyAppearance(msg.appearance || config.appearance);
    renderSection(activeSection);
  };

  window.mbReceive = window.mbPage = function (msg) {
    if (msg && Object.prototype.hasOwnProperty.call(handlers, msg.type)) handlers[msg.type](msg);
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  // What this copy or its system doesn't have is neither shown nor found.
  var store = MB.meta.fromStore ? "yes" : "no";
  var profile = MB.meta.otherProfile ? "other" : "main";
  function dropForeign(root) {
    root.querySelectorAll("[data-os], [data-store], [data-profile], [data-profiles]").forEach(function (row) {
      var data = row.dataset;
      var elsewhere = data.os && data.os.split(" ").indexOf(MB.meta.platform) < 0;
      var other = (data.profile && data.profile !== profile) || ("profiles" in data && !MB.meta.profiles);
      if (!elsewhere && !other && (!data.store || data.store === store)) return;
      row.remove();
      delete SECTIONS[row.id];
    });
  }
  dropForeign(document);
  Object.keys(SECTIONS).forEach(function (id) { dropForeign(sectionRoot(id)); });

  // Where the icon of the system can't follow the style, the group says so.
  var iconNote = MB.meta.fromStore ? "iconNoteStore" : MB.meta.platform === "macos" ? "iconNoteMac"
    : MB.meta.otherProfile ? "iconNoteProfile" : "";
  if (iconNote) {
    var iconGroup = sectionRoot("appearance").querySelector('[data-note="settings.appearance.iconNote"]');
    if (iconGroup) iconGroup.dataset.note = "settings.appearance." + iconNote;
  }

  document.title = MB.t("settings.title");
  MB.applyI18n();
  showSection();
  MB.send({ cmd: "getState" });
})();
