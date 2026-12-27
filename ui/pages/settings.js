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
    adblockSources: [],
    adblockRuleCount: 0,
    wallpaperUrl: null,
    latestImportBatch: null,
    restartRequired: [],
    defaultDownloadFolder: "",
  };
  var update = { stage: "idle" }; // the last "updateStatus" from Rust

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
    remove: ["M3 4.5h10M6 4.5V3.2a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.3M4.5 4.5l.6 8.3a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8.3"],
    search: ["M7 2.75a4.25 4.25 0 1 0 0 8.5 4.25 4.25 0 0 0 0-8.5Z", "m10.2 10.2 3.3 3.3"],
    export: ["M8 2.5v8M5 7.5 8 10.5l3-3M2.5 11.5V13a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1v-1.5"],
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
    var b = button("row-action", null, onClick);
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

  var saveTimer = null;
  function save(delay) {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () {
      saveTimer = null;
      MB.send({ cmd: "saveConfig", config: config });
      toast(MB.t("settings.saved"));
    }, delay || 0);
  }

  function rerender(id) {
    if (config && activeSection === id && mounted[id]) mounted[id].render();
  }

  // ------------------------------------------------------------------
  // Appearance preview: apply a choice before Rust echoes it
  // ------------------------------------------------------------------

  function resolvedTheme(a) {
    var dark = a.theme === "clean-light" ? "default-dark" : a.theme;
    if (a.colorMode === "light") return "clean-light";
    if (a.colorMode === "system" && !window.matchMedia("(prefers-color-scheme: dark)").matches) return "clean-light";
    return dark;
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

  // Rows that only matter while another switch is on.
  function renderDependencies(section) {
    section.querySelectorAll("[data-requires]").forEach(function (row) {
      var on = !!getPath(config, row.dataset.requires);
      row.classList.toggle("disabled", !on);
      row.querySelectorAll("input, select").forEach(function (c) { c.disabled = !on; });
    });
  }

  // Extra work after a path changes. Return false to skip the default save.
  var AFTER_CHANGE = {
    "appearance.toolbarButtons.home": function (on) { config.appearance.showHomeButton = on; },
    "appearance.toolbarButtons.sleepIndicator": function (on) { config.appearance.showMemoryIndicator = on; },
    "appearance.bookmarksBarMode": function (mode) { config.appearance.showBookmarksBar = mode === "always"; },
    // The custom theme and the regular border setting stay in step.
    "appearance.customTheme.borderIntensity": function (value) {
      config.appearance.borderIntensity = value;
      renderControls($("appearance"));
    },
    "appearance.borderIntensity": function (value) {
      if (config.appearance.theme === "custom") config.appearance.customTheme.borderIntensity = value;
      renderControls($("appearance"));
    },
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

  // ------------------------------------------------------------------
  // Dialogs: focus starts on the safe control, stays inside, and returns
  // ------------------------------------------------------------------

  var openDialog = null; // { root, close, returnTo }

  function mountDialogs() {
    var template = $("dialogs");
    if (!template) return;
    template.replaceWith(template.content);
    ["modal-backdrop", "uninstall-modal"].forEach(function (id) {
      var root = $(id);
      MB.applyI18n(root);
      root.addEventListener("mousedown", function (e) {
        if (e.target === root && openDialog) openDialog.close();
      });
    });
    wireConfirmDialog();
    wireUninstallDialog();
  }

  function showDialog(root, focusTarget, close) {
    openDialog = { root: root, close: close, returnTo: document.activeElement };
    root.hidden = false;
    root.classList.add("mb-fade-enter");
    root.firstElementChild.classList.add("mb-modal-enter");
    focusTarget.focus();
  }

  function hideDialog() {
    if (!openDialog) return;
    var closing = openDialog;
    openDialog = null;
    closing.root.hidden = true;
    if (closing.returnTo && document.contains(closing.returnTo)) closing.returnTo.focus();
  }

  document.addEventListener("keydown", function (e) {
    if (!openDialog) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      openDialog.close();
    } else if (e.key === "Tab") {
      var stops = Array.prototype.filter.call(openDialog.root.querySelectorAll("button, input"), function (node) {
        return !node.disabled && node.offsetParent !== null;
      });
      if (!stops.length) return e.preventDefault();
      var edge = e.shiftKey ? stops[0] : stops[stops.length - 1];
      if (document.activeElement === edge || !openDialog.root.contains(document.activeElement)) {
        e.preventDefault();
        (e.shiftKey ? stops[stops.length - 1] : stops[0]).focus();
      }
    }
  });

  var confirmation = null;

  // opts: title, desc, confirmLabel, onConfirm; optional items (list), and one of
  // ack (tick a box first) or word (type it first). `safe` marks a harmless action.
  function confirmAction(opts) {
    mountDialogs();
    confirmation = opts;
    $("modal-title").textContent = opts.title;
    $("modal-desc").textContent = opts.desc || "";
    $("modal-desc").hidden = !opts.desc;

    var list = $("modal-list");
    list.textContent = "";
    (opts.items || []).forEach(function (text) { list.appendChild(el("li", "", text)); });
    list.hidden = !list.childNodes.length;

    $("modal-check-row").hidden = !opts.ack;
    $("modal-ack").checked = false;
    $("modal-ack-label").textContent = opts.ack || "";

    $("modal-type-row").hidden = !opts.word;
    $("modal-type-label").textContent = opts.word ? MB.t("modal.typeToConfirm", { word: opts.word }) : "";
    $("modal-type-input").value = "";

    $("modal-confirm").textContent = opts.confirmLabel;
    $("modal-confirm").className = "btn " + (opts.safe ? "primary" : "confirm");
    updateConfirmButton();
    showDialog($("modal-backdrop"), $(opts.word ? "modal-type-input" : "modal-cancel"), hideDialog);
  }

  function updateConfirmButton() {
    $("modal-confirm").disabled =
      (!!confirmation.ack && !$("modal-ack").checked) ||
      (!!confirmation.word && $("modal-type-input").value.trim() !== confirmation.word);
  }

  function wireConfirmDialog() {
    var confirm = $("modal-confirm");
    $("modal-ack").addEventListener("change", updateConfirmButton);
    $("modal-type-input").addEventListener("input", updateConfirmButton);
    onEnter($("modal-type-input"), function () { confirm.click(); });
    onClick("modal-cancel", hideDialog);
    confirm.addEventListener("click", function () {
      hideDialog();
      confirmation.onConfirm();
    });
  }

  var uninstalling = false;

  function setUninstalling(on, message, isError) {
    uninstalling = on;
    setStatus($("uninstall-status"), message, isError ? "error" : "");
    updateUninstallDialog();
  }

  function updateUninstallDialog() {
    var erase = $("uninstall-delete-data");
    var sure = $("uninstall-confirm-wipe");
    if (!erase.checked) sure.checked = false;
    $("uninstall-danger-box").hidden = !erase.checked;
    erase.disabled = sure.disabled = $("btn-uninstall-cancel").disabled = uninstalling;
    $("btn-uninstall-confirm").disabled = uninstalling || (erase.checked && !sure.checked);
  }

  function openUninstallDialog() {
    mountDialogs();
    $("uninstall-delete-data").checked = false;
    setUninstalling(false, "");
    showDialog($("uninstall-modal"), $("btn-uninstall-cancel"), closeUninstallDialog);
  }

  function closeUninstallDialog() {
    if (!uninstalling) hideDialog();
  }

  function wireUninstallDialog() {
    $("uninstall-delete-data").addEventListener("change", function () { setUninstalling(false, ""); });
    $("uninstall-confirm-wipe").addEventListener("change", function () { setUninstalling(false, ""); });
    onClick("btn-uninstall-cancel", closeUninstallDialog);
    onClick("btn-uninstall-confirm", function () {
      setUninstalling(true, MB.t("uninstall.starting"));
      MB.send({ cmd: "uninstallApp", deleteData: $("uninstall-delete-data").checked });
    });
  }

  handlers.uninstallResult = function (msg) {
    if (!msg.ok && uninstalling) setUninstalling(false, MB.t("uninstall.error", { error: msg.error || "" }), true);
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
      var next = tabs[(tabs.indexOf(document.activeElement) + step + tabs.length) % tabs.length];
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

  var THEMES = [
    "default-dark", "oled-black", "graphite", "midnight", "nord-dark", "clean-light",
    "catppuccin-mocha", "tokyo-night", "rose-pine", "warm-charcoal", "custom",
  ];
  var ACCENTS = {
    blue: "#5e8bff",
    violet: "#8b7bff",
    purple: "#c678dd",
    pink: "#ff6b8b",
    amber: "#f5a524",
    green: "#4cc38a",
    teal: "#2ec4b6",
    gray: "#9aa4b2",
  };
  var DEFAULT_CUSTOM_THEME = {
    baseColor: "#0f1117",
    surfaceColor: "#181c26",
    accentColor: "#5e8bff",
    borderIntensity: "subtle",
  };

  // Miniature browser window, coloured per theme in pages.css.
  var THEME_PREVIEW =
    '<span class="tp-tabs"><span class="tp-dots"><i></i><i></i><i></i></span><span class="tp-tab"><span class="tp-tab-icon"></span>' +
    '<span class="tp-tab-bar"></span><span class="tp-tab-x"></span></span><span class="tp-plus"></span></span>' +
    '<span class="tp-nav"><span class="tp-arrows"><i></i><i></i></span><span class="tp-omni"></span>' +
    '<span class="tp-tools"><i></i><i></i></span></span>';

  SECTIONS.appearance = function () {
    var renderLanguage = bindLanguage($("language-select"));
    var renderZoom = bindRange("default-zoom", "defaultZoom", MB.percent);
    var renderMinSize = bindRange("web-font-min-size", "appearance.webFonts.minSize", function (v) { return v + " px"; });

    // Theme cards
    var cards = THEMES.map(function (id) {
      var card = button("theme-card", null, function () { pickTheme(id); });
      var preview = el("span", "theme-preview");
      preview.dataset.themePreview = id;
      preview.innerHTML = THEME_PREVIEW;
      card.dataset.themeId = id;
      card.setAttribute("role", "radio");
      card.appendChild(preview);
      card.appendChild(label("span", "theme-name", "settings.appearance.themes." + id));
      $("theme-grid").appendChild(card);
      return card;
    });

    function pickTheme(id) {
      if (!config) return;
      config.appearance.theme = id;
      if (id === "clean-light") config.appearance.colorMode = "light";
      else if (config.appearance.colorMode === "light") config.appearance.colorMode = "dark";
      apply();
      save();
    }

    // Accent
    var customAccent = $("custom-color");
    var swatches = Object.keys(ACCENTS).map(function (name) {
      var swatch = button("swatch", null, function () { setAccent(ACCENTS[name]); });
      swatch.dataset.color = ACCENTS[name];
      swatch.style.setProperty("--c", ACCENTS[name]);
      swatch.setAttribute("data-i18n-title", "settings.appearance.accents." + name);
      $("swatches").insertBefore(swatch, $("custom-color-wrap"));
      return swatch;
    });

    function setAccent(color, delay) {
      if (!config) return;
      config.appearance.accentColor = color;
      if (config.appearance.theme === "custom") config.appearance.customTheme.accentColor = color;
      apply();
      save(delay);
    }
    customAccent.addEventListener("input", function () { setAccent(customAccent.value.toLowerCase(), 250); });

    // Custom theme
    var colors = [
      { key: "baseColor", input: $("ct-base") },
      { key: "surfaceColor", input: $("ct-surface") },
      { key: "accentColor", input: $("ct-accent") },
    ];
    colors.forEach(function (c) {
      c.input.addEventListener("input", function () {
        if (!config) return;
        config.appearance.customTheme[c.key] = c.input.value.toLowerCase();
        if (c.key === "accentColor") config.appearance.accentColor = c.input.value.toLowerCase();
        apply();
        save(200);
      });
    });

    function useCustomTheme(theme) {
      config.appearance.customTheme = theme;
      config.appearance.accentColor = theme.accentColor;
      config.appearance.borderIntensity = theme.borderIntensity;
      apply();
      save();
    }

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
        config.appearance.theme = "custom";
        config.appearance.colorMode = "dark";
        useCustomTheme({
          baseColor: theme.baseColor.toLowerCase(),
          surfaceColor: theme.surfaceColor.toLowerCase(),
          accentColor: theme.accentColor.toLowerCase(),
          borderIntensity: ["none", "subtle", "crisp"].indexOf(theme.borderIntensity) !== -1 ? theme.borderIntensity : "subtle",
        });
      }, toast);
    });

    onClick("ct-reset", function () {
      if (config) useCustomTheme(Object.assign({}, DEFAULT_CUSTOM_THEME));
    });

    function apply() {
      applyLocalAppearance();
      renderControls($("appearance"));
      renderTheme();
    }

    function renderTheme() {
      var a = config.appearance;
      var custom = a.theme === "custom";
      cards.forEach(function (card) {
        var on = card.dataset.themeId === a.theme;
        card.classList.toggle("selected", on);
        card.setAttribute("aria-checked", on ? "true" : "false");
      });

      var preset = false;
      swatches.forEach(function (swatch) {
        var on = swatch.dataset.color === a.accentColor.toLowerCase();
        preset = preset || on;
        swatch.classList.toggle("selected", on);
        swatch.setAttribute("aria-pressed", on ? "true" : "false");
      });
      $("custom-color-wrap").classList.toggle("selected", !preset);
      customAccent.value = a.accentColor;

      $("custom-theme-card-wrap").hidden = !custom;
      $("border-row").hidden = custom; // the custom theme has its own border setting
      if (!custom) return;
      colors.forEach(function (c) {
        var value = isHexColor(a.customTheme[c.key]) ? a.customTheme[c.key].toLowerCase() : DEFAULT_CUSTOM_THEME[c.key];
        c.input.value = value;
        $(c.input.id + "-hex").textContent = value;
      });
      // MB.applyAppearance picks light or dark text from the base colour.
      var ink = document.documentElement.dataset.polarity === "light" ? "#14171f" : "#eef1f6";
      var ratio = MB.contrastRatio(colors[0].input.value, ink);
      setText($("ct-contrast"), MB.t(ratio >= 4.5 ? "settings.customTheme.contrastGood" : "settings.customTheme.contrastLow", {
        ratio: ratio.toFixed(1),
      }));
      $("ct-contrast").classList.toggle("low", ratio < 4.5);
    }

    return {
      render: function () {
        renderLanguage();
        renderZoom();
        renderMinSize();
        renderTheme();
      },
    };
  };

  // ------------------------------------------------------------------
  // 2. Toolbar & tabs
  // ------------------------------------------------------------------

  var TOOLBAR_BUTTONS = {
    backForward: "btnBackForward",
    reload: "btnReload",
    home: "btnHome",
    tabSearch: "tabSearchBtn",
    downloads: "btnDownloads",
    privateWindow: "btnPrivate",
    stats: "btnStats",
    shield: "btnShield",
    star: "btnStar",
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
      row.appendChild(label("span", "", "settings.appearance." + TOOLBAR_BUTTONS[name]));
      $("toolbar-buttons").appendChild(row);
    });
    return { render: function () {} };
  };

  // ------------------------------------------------------------------
  // 3. New Tab page, with a miniature that mirrors every option
  // ------------------------------------------------------------------

  var NEW_TAB_PRESETS = {
    minimal: { backgroundMode: "solid", showClock: false, showGreeting: false, showSearch: true, showNotes: false, linksColumns: 4 },
    focus: { backgroundMode: "gradient", showClock: true, showGreeting: true, showSearch: true, showNotes: false, linksColumns: 4 },
    dashboard: { showClock: true, showGreeting: true, showSearch: true, showNotes: true, linksColumns: 6 },
  };
  var MAX_WALLPAPER_BYTES = 2800000;
  var LINK_ICONS = { "wikipedia.org": "wikipedia", "github.com": "github", "youtube.com": "youtube", "news.ycombinator.com": "hackernews" };

  SECTIONS.newtab = function () {
    var stage = $("nt-preview-stage");
    var greeting = $("nt-greeting-text");
    var customHtml = $("nt-custom-html");
    var clockTimer = null;
    var renderedLinks = "";
    var renderDim = bindRange("nt-image-dim", "newTab.imageDim", MB.percent, renderPreview);

    Object.keys(NEW_TAB_PRESETS).forEach(function (name) {
      onClick("nt-preset-" + name, function () {
        if (!config) return;
        Object.assign(config.newTab, NEW_TAB_PRESETS[name]);
        renderControls($("newtab"));
        render();
        save();
      });
    });

    var gradients = [0, 1, 2, 3].map(function (n) {
      var swatch = button("gradient-swatch", null, function () {
        if (!config) return;
        config.newTab.gradientPreset = n;
        render();
        save();
      });
      swatch.dataset.grad = String(n);
      swatch.setAttribute("role", "radio");
      swatch.setAttribute("aria-label", String(n + 1));
      $("nt-gradient-grid").appendChild(swatch);
      return swatch;
    });

    pickFile("nt-upload-image", "nt-image-file", function (file) {
      if (file.type.indexOf("image/") !== 0) return;
      if (file.size > MAX_WALLPAPER_BYTES) {
        toast(MB.t("settings.newtab.pictureTooLarge"));
        return;
      }
      var reader = new FileReader();
      reader.onload = function () { MB.send({ cmd: "setNewTabWallpaper", dataUrl: reader.result }); };
      reader.readAsDataURL(file);
    });
    onClick("nt-clear-image", function () { MB.send({ cmd: "clearNewTabWallpaper" }); });
    onClick("nt-open-newtab", function () { MB.send({ cmd: "newTab" }); });

    greeting.addEventListener("input", function () {
      if (!config) return;
      config.newTab.greetingText = greeting.value.slice(0, 60);
      renderPreview();
      save(350);
    });
    customHtml.addEventListener("input", function () {
      if (!config) return;
      config.newTab.customHtml = customHtml.value.slice(0, 32768);
      save(400);
    });

    handlers.wallpaperResult = function (msg) {
      if (!msg.ok) return;
      state.wallpaperUrl = msg.wallpaperUrl || null;
      config.newTab.hasWallpaper = !!state.wallpaperUrl;
      if (state.wallpaperUrl) config.newTab.backgroundMode = "image";
      renderControls($("newtab"));
      render();
      toast(MB.t("settings.saved"));
    };

    function renderClock() {
      var nt = config.newTab;
      var now = new Date();
      $("nt-pv-clock").hidden = !nt.showClock;
      setText($("nt-pv-clock"), new Intl.DateTimeFormat(MB.meta.language || undefined, {
        hour: nt.clock24h ? "2-digit" : "numeric",
        minute: "2-digit",
        hourCycle: nt.clock24h ? "h23" : "h12",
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
      // Two rows at most. Four links and the "add" tile share one row of five.
      var all = config.quickLinks || [];
      var columns = config.newTab.linksColumns === 4 && all.length === 4 ? 5 : config.newTab.linksColumns;
      var links = all.slice(0, columns * 2 - 1);
      var grid = $("nt-pv-links");
      grid.style.setProperty("--cols", String(columns));
      $("nt-pv-shortcuts").dataset.cols = String(columns);
      $("nt-pv-shortcuts").dataset.shape = config.newTab.linksShape;
      var key = JSON.stringify([links, MB.meta.language]);
      if (key === renderedLinks) return;
      renderedLinks = key;
      grid.textContent = "";
      links.forEach(function (link) {
        var known = LINK_ICONS[MB.hostOf(link.url)];
        var mark;
        if (known) {
          mark = el("img");
          mark.src = "/assets/ql/" + known + ".svg";
          mark.alt = "";
        } else {
          mark = el("span", "nt-pv-mono", MB.monogram(link.title, link.url));
          mark.style.setProperty("--hue", String(MB.hueFor(MB.hostOf(link.url) || link.title || "")));
        }
        grid.appendChild(previewLink(link.title, mark));
      });
      grid.appendChild(previewLink(MB.t("newtab.addLink"), el("span", "", "+")));
    }

    function renderPreview() {
      var nt = config.newTab;
      var image = nt.backgroundMode === "image" && nt.hasWallpaper && state.wallpaperUrl;
      stage.dataset.bg = nt.backgroundMode === "gradient" ? "gradient" : image ? "image" : "solid";
      $("nt-pv-bg").dataset.grad = String(clamp(nt.gradientPreset, 0, 3));
      $("nt-pv-bg").style.backgroundImage = image ? 'url("' + state.wallpaperUrl.replace(/"/g, "") + '")' : "";
      $("nt-pv-dim").style.opacity = image ? String(clamp(nt.imageDim, 0, 85) / 100) : "0";
      // The page shows its name only when there is no clock or greeting.
      $("nt-pv-brand").hidden = nt.showClock || nt.showGreeting;
      setText($("nt-pv-wordmark"), MB.meta.appName || "");
      $("nt-pv-search").hidden = !nt.showSearch;
      $("nt-pv-shortcuts").hidden = nt.showQuickLinks === false;
      $("nt-pv-notes").hidden = !nt.showNotes;
      renderClock();
      renderLinks();
      syncClock();
    }

    function render() {
      var nt = config.newTab;
      $("nt-gradient-row").hidden = nt.backgroundMode !== "gradient";
      $("nt-image-row").hidden = nt.backgroundMode !== "image";
      $("nt-dim-row").hidden = nt.backgroundMode !== "image";
      $("nt-clear-image").hidden = !nt.hasWallpaper;
      gradients.forEach(function (swatch, n) {
        swatch.classList.toggle("selected", n === nt.gradientPreset);
        swatch.setAttribute("aria-checked", n === nt.gradientPreset ? "true" : "false");
      });
      renderDim();
      if (document.activeElement !== greeting) greeting.value = nt.greetingText || "";
      if (document.activeElement !== customHtml) customHtml.value = nt.customHtml || "";
      renderPreview();
    }

    return { render: render, hide: syncClock };
  };

  // ------------------------------------------------------------------
  // 4. On startup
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
    autostart.addEventListener("change", function () {
      MB.send({ cmd: "setAutostart", enabled: autostart.checked });
    });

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

      autostart.checked = state.autostartEnabled && !state.autostartBlocked;
      setStatus($("start-with-os-hint"), state.autostartBlocked ? MB.t("settings.startup.startWithOsBlocked") : "");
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
  // 5. Performance & memory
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
  // 6. Search & privacy
  // ------------------------------------------------------------------

  // [Standard, Strict] value of every protection the level controls.
  var PRIVACY_LEVELS = {
    adBlocker: [true, true],
    resistFingerprinting: [false, true],
    blockWebgl: [false, true],
    blockWebgpu: [false, true],
    webrtcIpProtection: [true, true],
    allowIndexedDb: [true, true],
    allowProtectedContent: [true, false],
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
    var engine = $("engine");
    var customUrl = $("custom-url");
    var rules = $("adblock-custom-rules");
    var urlError = false;
    var clearError = false;
    var listStatus = ""; // "" | updating | updated | upToDate | updateError

    // Search engine
    function isSearchTemplate(url) {
      return /^https?:\/\/[^\s/?#]+\.[^\s]+$/i.test(url);
    }

    function renderUrlHint() {
      setInvalid(customUrl, urlError);
      $("custom-hint").classList.toggle("error", urlError);
      setText($("custom-hint"), MB.t(urlError ? "settings.privacy.customUrlInvalid" : "settings.privacy.customUrlHint"));
    }

    function useCustomEngine() {
      if (!config) return;
      var url = customUrl.value.trim();
      urlError = !!url && !isSearchTemplate(url);
      renderUrlHint();
      if (!url || urlError) return;
      config.search.engine = "custom";
      config.search.customUrl = url;
      save();
    }

    engine.addEventListener("change", function () {
      if (!config) return;
      var custom = engine.value === "custom";
      $("custom-engine").hidden = !custom;
      if (custom && !isSearchTemplate(customUrl.value.trim())) {
        customUrl.focus();
      } else if (custom) {
        useCustomEngine();
      } else {
        config.search.engine = engine.value;
        save();
      }
    });
    customUrl.addEventListener("change", useCustomEngine);
    onEnter(customUrl, useCustomEngine);
    customUrl.addEventListener("input", function () {
      urlError = false;
      renderUrlHint();
    });

    // Filter lists
    rules.addEventListener("input", function () {
      if (!config) return;
      config.adblock.customRules = rules.value;
      save(400);
    });
    onClick("update-adblock-lists", function () {
      listStatus = "updating";
      renderLists();
      MB.send({ cmd: "updateAdblockLists" });
    });
    handlers.adblockUpdateStatus = function (msg) {
      if (typeof msg.ruleCount === "number") state.adblockRuleCount = msg.ruleCount;
      listStatus = msg.status === "updated" || msg.status === "upToDate" ? msg.status : "updateError";
      renderLists();
    };

    function renderLists() {
      var names = state.adblockSources.map(function (s) { return s.name; }).filter(Boolean).join(", ");
      setText($("adblock-in-use"), [
        names,
        state.adblockRuleCount
          ? MB.t("settings.adblock.ruleCount", { count: state.adblockRuleCount.toLocaleString(MB.meta.language || undefined) })
          : "",
      ].filter(Boolean).join(". "));
      setStatus(
        $("adblock-update-status"),
        listStatus ? MB.t("settings.adblock." + listStatus) : "",
        listStatus === "updateError" ? "error" : listStatus === "updated" ? "ok" : ""
      );
      $("update-adblock-lists").disabled = listStatus === "updating";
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
      confirmAction({
        title: MB.t("modal.clearTitle"),
        desc: MB.t("modal.clearSummary", { range: MB.t("settings.privacy.ranges." + message.range) }),
        items: items,
        ack: MB.t("modal.clearAcknowledge"),
        confirmLabel: MB.t("modal.clearFinalButton"),
        onConfirm: function () { MB.send(message); },
      });
    });

    onClick("delete-all-bookmarks", function () {
      confirmAction({
        title: MB.t("modal.dangerTitleBookmarks"),
        desc: MB.t("modal.dangerDescBookmarks"),
        word: MB.t("modal.confirmWordDelete"),
        confirmLabel: MB.t("modal.deleteBookmarks"),
        onConfirm: function () { MB.send({ cmd: "deleteAllBookmarks", confirm: "DELETE" }); },
      });
    });
    onClick("factory-reset", function () {
      confirmAction({
        title: MB.t("modal.dangerTitleFactory"),
        desc: MB.t("modal.dangerDescFactory"),
        word: MB.t("modal.confirmWordReset"),
        confirmLabel: MB.t("modal.eraseProfile"),
        onConfirm: function () { MB.send({ cmd: "factoryReset", confirm: "RESET" }); },
      });
    });

    return {
      render: function () {
        if (document.activeElement !== customUrl && document.activeElement !== engine) {
          engine.value = config.search.engine;
          customUrl.value = config.search.customUrl || "";
          $("custom-engine").hidden = config.search.engine !== "custom";
        }
        if (document.activeElement !== rules) rules.value = config.adblock.customRules || "";
        if (state.stats) setText($("blocked-count"), MB.t("settings.privacy.blockedCount", { count: state.stats.blocked }));
        $("erase-private-notice").hidden = !state.isPrivate;
        // Windows only. Private windows never use it.
        var smartScreen = $("smart-screen");
        if (smartScreen) {
          smartScreen.classList.toggle("disabled", !!state.isPrivate);
          smartScreen.querySelector("input").disabled = !!state.isPrivate;
        }
        $("delete-all-bookmarks").disabled = $("factory-reset").disabled = !!state.isPrivate;
        renderUrlHint();
        renderClearHint();
        renderLists();
        renderAllowedSites();
      },
    };
  };

  function clearedToast(doneKey) {
    return function (msg) { toast(MB.t(msg.ok ? doneKey : "settings.privacy.clearFailed")); };
  }
  // Files and passwords share this answer: the section that is open shows it.
  handlers.importFailed = function (msg) {
    if (activeSection === "migration") handlers.importResult(Object.assign({ ok: false }, msg));
    else toast(MB.t("settings.migration.importFailed", { error: msg.error || "" }));
  };
  handlers.cleared = clearedToast("settings.privacy.cleared");
  handlers.bookmarksDeleted = clearedToast("settings.privacy.bookmarksDeleted");
  handlers.factoryResetDone = function (msg) {
    if (msg.private) toast(MB.t("settings.privacy.privateNotice"));
    else clearedToast("settings.privacy.profileErased")(msg);
  };

  // ------------------------------------------------------------------
  // 7. Autofill & vault (asked from Rust only when the section opens)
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
  // `row` describes an entry in the list; `secret` can be shown and copied.
  var VAULT = {
    passwords: {
      kind: "password",
      cmd: "Password",
      prefix: "vp",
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
        return { site: item.origin, title: host, sub: item.username, note: item.note, secret: item.password };
      },
    },
    payments: {
      kind: "payment",
      cmd: "Payment",
      prefix: "vpay",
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
          secret: item.number,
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
          secret: item.number,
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
    VAULT_TABS.forEach(function (tab) { entries[tab] = []; });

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

      // Secrets never linger in a hidden form.
      function closeForm() {
        editing = 0;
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
        if (info.secret && revealed[item.id]) text.appendChild(el("div", "hint secret", info.secret));
        if (info.note) text.appendChild(el("div", "hint", info.note));
        row.appendChild(text);

        var tools = el("div", "row-tools");
        if (info.secret && !info.copyOnly) {
          tools.appendChild(iconButton(revealed[item.id] ? "hide" : "show", revealed[item.id] ? "settings.autofill.hide" : "settings.autofill.reveal", function () {
            revealed[item.id] = !revealed[item.id];
            var next = buildRow(item);
            row.replaceWith(next);
            next.querySelector(".row-action").focus();
          }));
        }
        if (info.secret) {
          tools.appendChild(iconButton("copy", "settings.autofill.copy", function () {
            MB.send({ cmd: "copySecret", text: info.secret });
          }));
        }
        var edit = iconButton("edit", "settings.autofill.edit", function () { openForm(item); });
        var remove = iconButton("remove", "settings.autofill.delete", function () {
          confirmAction({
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

    function render() {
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
      confirmAction({
        safe: true,
        title: MB.t("modal.exportPasswordsTitle"),
        desc: MB.t("settings.autofill.exportCsvWarning"),
        ack: MB.t("modal.exportPasswordsAck"),
        confirmLabel: MB.t("modal.exportPasswords"),
        onConfirm: function () { MB.send({ cmd: "vaultExportPasswordsCsv" }); },
      });
    });
    onClick("vp-clear-all", function () {
      confirmAction({
        title: MB.t("modal.deletePasswordsTitle"),
        desc: MB.t("modal.deletePasswordsDesc"),
        word: MB.t("modal.confirmWordDelete"),
        confirmLabel: MB.t("modal.deletePasswords"),
        onConfirm: function () { MB.send({ cmd: "vaultClearPasswords", confirm: "DELETE" }); },
      });
    });
    onClick("vault-wipe-all", function () {
      confirmAction({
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
      } else {
        requested = false;
        if (msg.error) toast(msg.error);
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
        ? MB.t("settings.autofill.csvExported", { path: msg.path || "" })
        : MB.t("settings.migration.exportFailed", { error: msg.error || "" }));
    };
    handlers.secretCopied = function () { toast(MB.t("settings.autofill.copied")); };

    return {
      render: render,
      show: function () {
        if (!requested) MB.send({ cmd: "vaultList" });
        requested = true;
      },
    };
  };

  // ------------------------------------------------------------------
  // 8. Downloads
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
      confirmAction({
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
  // 9. Site scripts & styles
  // ------------------------------------------------------------------

  SECTIONS.userscripts = function () {
    var MAX_CODE_BYTES = 64 * 1024;
    var rules = [];
    var editing = null; // the rule being edited; null for a new one
    var pendingPlugins = []; // candidates when choosing individual plugins from a bundle
    var editor = $("script-editor");
    var picker = $("plugin-import-picker");
    var pickerList = $("plugin-picker-list");
    var pickerImportBtn = $("plugin-picker-import");
    var nameInput = $("rule-name");
    var patternInput = $("rule-pattern");

    function stripScriptExt(fileName) {
      return String(fileName || "").replace(/\.(gunwale|user\.js|mjs|js|css|json)$/i, "").trim();
    }

    function utf8ByteLen(text) {
      if (typeof TextEncoder === "function") return new TextEncoder().encode(text).length;
      return unescape(encodeURIComponent(text)).length;
    }

    function parseUserscriptMeta(text) {
      var match = /\/\/\s*==UserScript==([\s\S]*?)\/\/\s*==\/UserScript==/i.exec(text);
      var meta = { name: "", patterns: [] };
      if (!match) return meta;
      match[1].split(/\r?\n/).forEach(function (line) {
        var m = /^\s*\/\/\s*@(\w+)\s+(.+?)\s*$/.exec(line);
        if (!m) return;
        var key = m[1].toLowerCase();
        var value = m[2].trim();
        if (key === "name" && !meta.name) meta.name = value;
        else if ((key === "match" || key === "include") && value) meta.patterns.push(value);
      });
      return meta;
    }

    function normalizeImportedRule(raw) {
      if (!raw || typeof raw !== "object") return null;
      var pattern = "";
      if (Array.isArray(raw.sites)) {
        pattern = raw.sites.map(function (s) { return typeof s === "string" ? s.trim() : ""; }).filter(Boolean).join(", ");
      }
      if (!pattern && typeof raw.pattern === "string") pattern = raw.pattern.trim();
      if (!pattern) return null;
      return {
        id: typeof raw.id === "string" && raw.id.trim() ? raw.id.trim() : "rule-" + Date.now() + "-" + Math.floor(Math.random() * 10000),
        name: typeof raw.name === "string" && raw.name.trim() ? raw.name.trim() : pattern,
        pattern: pattern,
        enabled: raw.enabled === undefined ? true : !!raw.enabled,
        css: typeof raw.css === "string" ? raw.css : "",
        js: typeof raw.js === "string" ? raw.js : "",
      };
    }

    function openEditor(rule, focusField) {
      editing = rule;
      nameInput.value = rule ? rule.name || "" : "";
      patternInput.value = rule ? rule.pattern || "" : "";
      $("rule-css").value = rule ? rule.css || "" : "";
      $("rule-js").value = rule ? rule.js || "" : "";
      setInvalid(patternInput, false);
      editor.hidden = false;
      (focusField || nameInput).focus();
    }

    function openEditorWithDraft(draft, fileName, codeText) {
      var target = draft.pattern ? nameInput : patternInput;
      openEditor(draft, target);
      // Treat as a new rule when saving (not overwriting an existing rule).
      editing = null;
      toast(MB.t(
        utf8ByteLen(codeText) > MAX_CODE_BYTES ? "settings.scripts.tooLong" : "settings.scripts.imported",
        { name: fileName }
      ));
    }

    function closePicker() {
      pendingPlugins = [];
      pickerList.textContent = "";
      picker.hidden = true;
    }

    function openPluginPicker(candidates) {
      pendingPlugins = candidates.map(function (rule) {
        return { rule: rule, checked: true };
      });
      pickerList.textContent = "";
      pendingPlugins.forEach(function (item) {
        var row = el("label", "choice");
        var box = el("input");
        box.type = "checkbox";
        box.checked = true;
        box.addEventListener("change", function () {
          item.checked = box.checked;
          pickerImportBtn.disabled = !pendingPlugins.some(function (p) { return p.checked; });
        });
        var text = el("span", "text");
        text.appendChild(el("span", "label", item.rule.name || item.rule.pattern));
        text.appendChild(el("span", "hint code", item.rule.pattern));
        row.appendChild(box);
        row.appendChild(text);
        pickerList.appendChild(row);
      });
      pickerImportBtn.disabled = !pendingPlugins.length;
      picker.hidden = false;
    }

    function parsePluginText(text) {
      var parsed;
      try { parsed = JSON.parse(text); } catch (_) { return { error: true, items: [], parsed: null }; }
      var list = Array.isArray(parsed)
        ? parsed
        : (parsed && Array.isArray(parsed.plugins)
          ? parsed.plugins
          : (parsed && Array.isArray(parsed.rules) ? parsed.rules : [parsed]));
      return {
        error: false,
        items: list.map(normalizeImportedRule).filter(Boolean),
        parsed: parsed,
      };
    }

    function importScriptFiles(fileList) {
      if (state.isPrivate || !fileList || !fileList.length) return;
      var files = Array.prototype.slice.call(fileList);
      if (files.length === 1) {
        importSingleFile(files[0]);
        return;
      }
      var remaining = files.length;
      var imported = [];
      var hadError = false;
      function doneOne() {
        remaining -= 1;
        if (remaining > 0) return;
        if (imported.length) {
          rules = rules.concat(imported);
          render();
          saveRules();
          toast(MB.t(
            imported.length === 1 ? "settings.scripts.importedSingle" : "settings.scripts.importedRules",
            imported.length === 1 ? { name: imported[0].name || imported[0].pattern } : { count: imported.length }
          ));
        } else if (hadError) {
          toast(MB.t("settings.scripts.invalidJson"));
        }
      }
      files.forEach(function (file) {
        var fileName = String(file.name || "");
        var isPlugin = /\.gunwale$/i.test(fileName);
        var isJson = /\.json$/i.test(fileName);
        var isJs = /\.(user\.js|mjs|js)$/i.test(fileName);
        if (!isPlugin && !isJson && !isJs) {
          hadError = true;
          doneOne();
          return;
        }
        MB.readFile(file, function (text) {
          if (isPlugin || isJson) {
            var res = parsePluginText(text);
            if (!res.error && res.items.length) imported = imported.concat(res.items);
            else hadError = true;
          } else {
            var meta = parseUserscriptMeta(text);
            if (meta.patterns.length) {
              imported.push({
                id: "rule-" + Date.now() + "-" + Math.floor(Math.random() * 10000),
                name: meta.name || stripScriptExt(fileName),
                pattern: meta.patterns.join(", "),
                enabled: true,
                css: "",
                js: text,
              });
            } else {
              hadError = true;
            }
          }
          doneOne();
        }, function () {
          hadError = true;
          doneOne();
        });
      });
    }

    function importSingleFile(file) {
      if (state.isPrivate) return;
      var fileName = String(file.name || "");
      var isPlugin = /\.gunwale$/i.test(fileName);
      var isJson = /\.json$/i.test(fileName);
      var isJs = /\.(user\.js|mjs|js)$/i.test(fileName);
      var isCss = /\.css$/i.test(fileName);
      if (!isPlugin && !isJson && !isJs && !isCss) {
        toast(MB.t("settings.scripts.wrongFile"));
        return;
      }
      MB.readFile(file, function (text) {
        if (isPlugin || isJson) {
          var res = parsePluginText(text);
          if (res.error) {
            toast(MB.t("settings.scripts.invalidJson"));
            return;
          }
          if (!res.items.length) {
            // If a single .gunwale file omitted sites, open it in the editor so the user can fill them in.
            var parsed = res.parsed;
            if (isPlugin && parsed && typeof parsed === "object" && !Array.isArray(parsed) && (parsed.css || parsed.js)) {
              openEditorWithDraft({
                name: typeof parsed.name === "string" && parsed.name.trim() ? parsed.name.trim() : stripScriptExt(fileName),
                pattern: "",
                css: typeof parsed.css === "string" ? parsed.css : "",
                js: typeof parsed.js === "string" ? parsed.js : "",
              }, fileName, String(parsed.css || "") + String(parsed.js || ""));
              return;
            }
            toast(MB.t("settings.scripts.invalidJson"));
            return;
          }
          if (res.items.length > 1) {
            openPluginPicker(res.items);
            return;
          }
          rules = rules.concat(res.items);
          render();
          saveRules();
          toast(MB.t("settings.scripts.importedSingle", { name: res.items[0].name || res.items[0].pattern }));
          return;
        }
        if (isJs) {
          var meta = parseUserscriptMeta(text);
          openEditorWithDraft({
            name: meta.name || stripScriptExt(fileName),
            pattern: meta.patterns.join(", "),
            css: "",
            js: text,
          }, fileName, text);
          return;
        }
        openEditorWithDraft({
          name: stripScriptExt(fileName),
          pattern: "",
          css: text,
          js: "",
        }, fileName, text);
      }, function (err) { toast(err); });
    }

    function importJsIntoEditor(file) {
      if (state.isPrivate) return;
      var fileName = String(file.name || "");
      if (!/\.(user\.js|mjs|js)$/i.test(fileName)) {
        toast(MB.t("settings.scripts.wrongFile"));
        return;
      }
      MB.readFile(file, function (text) {
        var meta = parseUserscriptMeta(text);
        $("rule-js").value = text;
        if (!nameInput.value.trim()) nameInput.value = meta.name || stripScriptExt(fileName);
        if (!patternInput.value.trim() && meta.patterns.length) {
          patternInput.value = meta.patterns.join(", ");
          setInvalid(patternInput, false);
        }
        toast(MB.t(
          utf8ByteLen(text) > MAX_CODE_BYTES ? "settings.scripts.tooLong" : "settings.scripts.imported",
          { name: fileName }
        ));
      }, function (err) { toast(err); });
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
      var exportBtn = button("btn", MB.t("settings.scripts.exportRow"), function () {
        MB.send({ cmd: "exportUserscripts", ruleId: rule.id });
      });
      exportBtn.title = MB.t("settings.scripts.exportPlugin");
      tools.appendChild(exportBtn);
      tools.appendChild(iconButton("edit", "settings.scripts.edit", function () { openEditor(rule); }));
      tools.appendChild(iconButton("remove", "settings.scripts.delete", function () {
        confirmAction({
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
      $("import-script").disabled = !!state.isPrivate;
      $("export-script").disabled = !!state.isPrivate || !rules.length;
      $("rule-js-import").disabled = !!state.isPrivate;
      list.hidden = !!state.isPrivate;
      if (state.isPrivate) {
        closeEditor();
        closePicker();
        return;
      }
      rules.forEach(function (rule) { list.appendChild(buildRow(rule)); });
      if (!rules.length) list.appendChild(el("p", "empty", MB.t("settings.scripts.empty")));
    }

    onClick("add-script", function () { openEditor(null); });
    onClick("export-script", function () { MB.send({ cmd: "exportUserscripts", ruleId: null }); });
    var importFileInput = $("import-script-file");
    onClick("import-script", function () { importFileInput.click(); });
    importFileInput.addEventListener("change", function () {
      var files = importFileInput.files ? Array.prototype.slice.call(importFileInput.files) : [];
      importFileInput.value = "";
      if (files.length) importScriptFiles(files);
    });
    onClick("plugin-picker-all", function () {
      var allChecked = pendingPlugins.every(function (p) { return p.checked; });
      var next = !allChecked;
      pickerList.querySelectorAll('input[type="checkbox"]').forEach(function (box, idx) {
        box.checked = next;
        if (pendingPlugins[idx]) pendingPlugins[idx].checked = next;
      });
      pickerImportBtn.disabled = !next;
    });
    onClick("plugin-picker-cancel", closePicker);
    onClick("plugin-picker-import", function () {
      var chosen = pendingPlugins.filter(function (p) { return p.checked; }).map(function (p) { return p.rule; });
      closePicker();
      if (!chosen.length) return;
      rules = rules.concat(chosen);
      render();
      saveRules();
      toast(MB.t(
        chosen.length === 1 ? "settings.scripts.importedSingle" : "settings.scripts.importedRules",
        chosen.length === 1 ? { name: chosen[0].name || chosen[0].pattern } : { count: chosen.length }
      ));
    });
    pickFile("rule-js-import", "rule-js-file", importJsIntoEditor);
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
    handlers.userscriptsExported = function (msg) {
      var status = $("scripts-export-status");
      if (msg.ok) {
        var count = Number(msg.count) || 1;
        var text = count > 1
          ? MB.t("settings.scripts.exportedCount", { count: count, path: msg.path || "" })
          : MB.t("settings.scripts.exported", { path: msg.path || "" });
        setStatus(status, text, "ok");
        toast(text);
      } else {
        setStatus(status, MB.t("settings.scripts.exportFailed", { error: msg.error || "" }), "error");
      }
    };

    return { render: render, show: function () { MB.send({ cmd: "getUserscripts" }); } };
  };

  // ------------------------------------------------------------------
  // 10. Import & export
  // ------------------------------------------------------------------

  SECTIONS.migration = function () {
    var browsers = [];
    var selectedId = "";
    var scanning = false;
    var scanned = false;
    var preview = null;
    var loadingPreview = false;
    var importing = false;
    var pendingFile = null; // "html" | "json"
    var undoArmed = null;

    var impBookmarks = $("imp-bookmarks");
    var impFolders = $("imp-preserve-folders");
    var impHistory = $("imp-history");
    var impQuickLinks = $("imp-quicklinks");
    var impEngines = $("imp-search-engines");
    var historyRange = $("imp-history-range");
    var kinds = [impBookmarks, impHistory, impQuickLinks, impEngines];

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
      setText($("undo-import-btn"), MB.t(undoArmed ? "settings.migration.undoConfirm" : "settings.migration.undoLast"));
      $("undo-import-btn").classList.toggle("confirm", !!undoArmed);
    }

    // Step 1: pick a browser profile
    function selected() {
      return browsers.filter(function (b) { return b.id === selectedId; })[0] || null;
    }

    function scan() {
      scanned = scanning = true;
      renderBrowsers();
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
      list.hidden = scanning || !browsers.length;
      setStatus($("browsers-hint"), scanning
        ? MB.t("settings.migration.detecting")
        : scanned && !browsers.length ? MB.t("settings.migration.noBrowsers") : "");
      $("scan-browsers").disabled = scanning;
      $("wiz-next-1").disabled = scanning || !selected();
    }

    handlers.browsers = function (msg) {
      scanning = false;
      browsers = Array.isArray(msg.browsers) ? msg.browsers : [];
      if (!selected()) {
        selectedId = browsers.length ? browsers[0].id : "";
        preview = null;
      }
      renderBrowsers();
    };

    onClick("wiz-next-1", function () {
      if (!selected()) return;
      setStep(2);
      if (!preview || preview.browserId !== selectedId) requestPreview();
      else renderPreview();
    });
    onClick("wiz-back-2", function () { setStep(1); });
    onClick("wiz-restart", function () { setStep(1); });

    // Step 2: pick what to bring over
    function requestPreview() {
      loadingPreview = true;
      preview = null;
      renderPreview();
      MB.send({ cmd: "previewBrowser", browserId: selectedId, historyRange: historyRange.value });
    }
    historyRange.addEventListener("change", function () { if (selected()) requestPreview(); });

    handlers.browserPreview = function (msg) {
      loadingPreview = false;
      preview = msg.preview || null;
      renderPreview();
    };

    function renderPreview() {
      var b = selected();
      if (!b) return;
      setText($("wiz-selected-name"), b.profileName && b.profileName !== b.name ? b.name + " (" + b.profileName + ")" : b.name);
      var engineName = preview && preview.detectedDefaultSearch && preview.detectedDefaultSearch.name;
      setStatus($("wiz-preview-hint"), loadingPreview
        ? MB.t("settings.migration.previewLoading")
        : engineName ? MB.t("settings.migration.previewEngine", { name: engineName }) : "");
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
    var PROGRESS_TEXT = {
      history: "progressHistory",
      search: "progressSearch",
      searchEngines: "progressSearch",
      saving: "progressSaving",
      done: "progressSaving",
    };

    function showProgress(stage, percent) {
      var pct = clamp(percent, 0, 100);
      setStep(3);
      $("wiz-progress-area").hidden = false;
      $("wiz-result-area").hidden = true;
      setText($("wiz-progress-label"), MB.t("settings.migration." + (PROGRESS_TEXT[stage] || "progressReading")));
      setText($("wiz-progress-pct"), MB.percent(pct));
      $("wiz-progress-bar").style.transform = "scaleX(" + pct / 100 + ")";
    }
    handlers.importProgress = function (msg) { showProgress(msg.stage, msg.percent); };

    onClick("import-browser", function () {
      if (!selected() || importing) return;
      pendingFile = null;
      importing = true;
      renderImportButton();
      showProgress("reading", 5);
      MB.send({
        cmd: "importFromBrowserV3",
        browserId: selectedId,
        bookmarks: chosen(impBookmarks),
        preserveFolders: chosen(impFolders),
        history: chosen(impHistory),
        historyRange: historyRange.value,
        quickLinks: chosen(impQuickLinks),
        searchEngines: chosen(impEngines),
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
      var error = msg.error || (Array.isArray(msg.errors) ? msg.errors.join("; ") : "");
      if (msg.ok === false || (error && msg.ok !== true)) {
        var failed = MB.t("settings.migration.importFailed", { error: error });
        if (fromFile) {
          setStatus($("files-status"), failed, "error");
          toast(failed);
        } else showResult(failed, "error", []);
        return;
      }
      if (kind === "html") {
        setStatus($("files-status"), MB.t("settings.migration.htmlImported", { count: pick(msg.bookmarksImported, msg.count) }), "ok");
        return;
      }
      if (fromFile) {
        setStatus($("files-status"), MB.t("settings.migration.jsonImported"), "ok");
        MB.send({ cmd: "getState" });
        MB.send({ cmd: "getUserscripts" });
        return;
      }
      showResult("", "", [
        ["importBookmarks", pick(msg.bookmarksImported, msg.bookmarksAdded)],
        ["foldersAdded", msg.foldersAdded || 0],
        ["importHistory", pick(msg.historyImported, msg.historyAdded)],
        ["importQuickLinks", msg.quickLinksAdded || 0],
        ["searchEnginesFound", msg.searchEnginesFound || 0],
        ["duplicatesSkipped", pick(msg.bookmarksSkipped, msg.duplicatesSkipped)],
      ]);
    }
    handlers.importResult = handleImport;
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
        MB.send({ cmd: "importPortableConfig", json: text });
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

    if (!MB.meta.fromStore) onClick("btn-open-uninstall-data", openUninstallDialog);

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
  // 11. About & updates
  // ------------------------------------------------------------------

  SECTIONS.about = function () {
    var renderLanguage = bindLanguage($("language"));

    $("about-version").textContent = MB.meta.displayVersion || MB.meta.version || "";
    $("about-version").title = MB.meta.version || "";
    $("about-repo").textContent = (MB.meta.repository || "").replace(/^https?:\/\//, "");
    $("about-repo").href = MB.meta.repository || "#";

    onClick("reset", function () {
      confirmAction({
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
    // The Store updates and removes its own copy.
    if (MB.meta.fromStore) return { render: renderLanguage };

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
    update = msg;
    rerender("about");
  };

  // ------------------------------------------------------------------
  // Navigation
  // ------------------------------------------------------------------

  function renderSection(id) {
    if (!config) return;
    renderControls($(id));
    mounted[id].render();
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
    if (openDialog) return;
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
    renderSection(activeSection);
    searchIndex = null;
    renderSearch();
  };

  handlers.locale = function (msg) {
    if (msg.strings) MB.setLocale(msg.strings, msg.meta || {});
  };

  handlers.state = function (msg) {
    // An edit waiting to be saved is newer than what Rust knows.
    if (!config || !saveTimer) config = msg.config;
    Object.keys(state).forEach(function (key) {
      if (msg[key] !== undefined) state[key] = msg[key];
    });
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
  Object.keys(SECTIONS).forEach(function (id) {
    sectionRoot(id).querySelectorAll("[data-os], [data-store]").forEach(function (row) {
      var data = row.dataset;
      if ((data.os && data.os !== MB.meta.platform) || (data.store && data.store !== store)) row.remove();
    });
  });

  document.title = MB.t("settings.title");
  MB.applyI18n();
  showSection();
  MB.send({ cmd: "getState" });
})();
