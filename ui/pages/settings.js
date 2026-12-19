// Settings page. Controls are bound to config paths with data attributes:
//   <input class="switch" data-bind="performance.memorySaver">
//   <input type="radio" name="appearance.layout" value="compact">
//   <select data-bind="performance.sleepAfter">
// Every change is saved immediately; Rust validates and echoes the result.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };
  var config = null;
  var saveTimer = null;
  var toastTimer = null;

  var ACCENTS = [
    "#5e8bff", // blue (default)
    "#8b7bff", // violet
    "#c678dd", // orchid
    "#ff6b8b", // rose
    "#f5a524", // amber
    "#4cc38a", // green
    "#2ec4b6", // teal
    "#9aa4b2", // graphite
  ];

  document.title = MB.t("settings.title");
  MB.applyI18n();

  // ------------------------------------------------------------------
  // Helpers
  // ------------------------------------------------------------------

  function getPath(obj, path) {
    return path.split(".").reduce(function (o, k) { return o == null ? undefined : o[k]; }, obj);
  }

  function setPath(obj, path, value) {
    var keys = path.split(".");
    var last = keys.pop();
    var target = keys.reduce(function (o, k) {
      if (o[k] == null || typeof o[k] !== "object") o[k] = {};
      return o[k];
    }, obj);
    target[last] = value;
  }

  function toast(text) {
    var el = $("toast");
    el.textContent = text;
    el.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { el.classList.remove("show"); }, 1400);
  }

  function save(delay) {
    if (!config) return;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(function () {
      MB.send({ cmd: "saveConfig", config: config });
      toast(MB.t("settings.saved"));
    }, delay || 0);
  }

  // Two-click confirmation without blocking dialogs.
  function confirmButton(button, confirmKey, action) {
    var armed = false;
    var timer = null;
    var original = button.textContent;
    button.addEventListener("click", function () {
      if (!armed) {
        armed = true;
        original = button.textContent;
        button.textContent = MB.t(confirmKey);
        button.classList.add("confirm");
        timer = setTimeout(reset, 4000);
        return;
      }
      reset();
      action();
    });
    function reset() {
      clearTimeout(timer);
      armed = false;
      button.textContent = original;
      button.classList.remove("confirm");
    }
  }

  function isValidTemplate(url) {
    return /^https?:\/\/[^\s/?#]+\.[^\s]+$/i.test(url.trim());
  }

  // ------------------------------------------------------------------
  // Navigation between sections
  // ------------------------------------------------------------------

  function showSection() {
    var id = (location.hash || "#appearance").slice(1);
    if (!$(id) || !$(id).classList.contains("section")) id = "appearance";
    document.querySelectorAll(".section").forEach(function (s) { s.hidden = s.id !== id; });
    document.querySelectorAll(".sidebar a").forEach(function (a) {
      a.classList.toggle("active", a.dataset.section === id);
    });
  }

  window.addEventListener("hashchange", showSection);
  showSection();

  // ------------------------------------------------------------------
  // Accent colour
  // ------------------------------------------------------------------

  var swatchBox = $("swatches");
  var customWrap = $("custom-color-wrap");
  ACCENTS.forEach(function (color) {
    var b = document.createElement("button");
    b.type = "button";
    b.className = "swatch";
    b.dataset.color = color;
    b.style.setProperty("--c", color);
    b.setAttribute("aria-label", color);
    b.addEventListener("click", function () {
      if (!config) return;
      config.appearance.accentColor = color;
      MB.applyAppearance(config.appearance);
      renderAccent();
      save();
    });
    swatchBox.insertBefore(b, customWrap);
  });

  $("custom-color").addEventListener("input", function (e) {
    if (!config) return;
    config.appearance.accentColor = e.target.value.toLowerCase();
    MB.applyAppearance(config.appearance);
    renderAccent();
    save(250);
  });

  function renderAccent() {
    var current = (config.appearance.accentColor || "").toLowerCase();
    var preset = false;
    swatchBox.querySelectorAll(".swatch").forEach(function (s) {
      var on = s.dataset.color === current;
      preset = preset || on;
      s.classList.toggle("selected", on);
    });
    customWrap.classList.toggle("selected", !preset);
    $("custom-color").value = current || "#5e8bff";
  }

  // ------------------------------------------------------------------
  // Generic bindings
  // ------------------------------------------------------------------

  document.querySelectorAll("[data-bind]").forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config) return;
      var value = el.type === "checkbox" ? el.checked : el.value;
      setPath(config, el.dataset.bind, value);
      renderDependencies();
      save();
    });
  });

  document.querySelectorAll('.segmented input[type="radio"]').forEach(function (el) {
    el.addEventListener("change", function () {
      if (!config || !el.checked) return;
      setPath(config, el.name, el.value);
      MB.applyAppearance(config.appearance);
      save();
    });
  });

  function renderBindings() {
    document.querySelectorAll("[data-bind]").forEach(function (el) {
      var value = getPath(config, el.dataset.bind);
      if (el.type === "checkbox") el.checked = !!value;
      else if (value != null) el.value = String(value);
    });
    document.querySelectorAll('.segmented input[type="radio"]').forEach(function (el) {
      el.checked = getPath(config, el.name) === el.value;
    });
    renderDependencies();
  }

  // Dim settings that only matter when another one is on.
  function renderDependencies() {
    document.querySelectorAll("[data-requires]").forEach(function (row) {
      var on = !!getPath(config, row.dataset.requires);
      row.classList.toggle("disabled", !on);
      row.querySelectorAll("input, select").forEach(function (c) { c.disabled = !on; });
    });
  }

  // ------------------------------------------------------------------
  // Search engine (custom template needs validation before saving)
  // ------------------------------------------------------------------

  var engine = $("engine");
  var customUrl = $("custom-url");
  var customHint = $("custom-hint");

  function setCustomError(on) {
    customUrl.classList.toggle("invalid", on);
    customHint.classList.toggle("error", on);
    customHint.textContent = MB.t(on ? "settings.privacy.customUrlInvalid" : "settings.privacy.customUrlHint");
  }

  engine.addEventListener("change", function () {
    if (!config) return;
    $("custom-engine").hidden = engine.value !== "custom";
    if (engine.value === "custom") {
      if (isValidTemplate(customUrl.value)) {
        config.search.engine = "custom";
        config.search.customUrl = customUrl.value.trim();
        save();
      } else {
        customUrl.focus();
      }
      return;
    }
    config.search.engine = engine.value;
    save();
  });

  function commitCustom() {
    if (!config) return;
    var value = customUrl.value.trim();
    if (!isValidTemplate(value)) {
      setCustomError(value.length > 0);
      return;
    }
    setCustomError(false);
    config.search.engine = "custom";
    config.search.customUrl = value;
    save();
  }

  customUrl.addEventListener("change", commitCustom);
  customUrl.addEventListener("keydown", function (e) {
    if (e.key === "Enter") commitCustom();
  });
  customUrl.addEventListener("input", function () { setCustomError(false); });

  function renderSearch() {
    var focused = document.activeElement === customUrl || document.activeElement === engine;
    if (!focused) {
      engine.value = config.search.engine;
      customUrl.value = config.search.customUrl || "";
      $("custom-engine").hidden = config.search.engine !== "custom";
    }
  }

  // ------------------------------------------------------------------
  // Actions
  // ------------------------------------------------------------------

  $("sleep-now").addEventListener("click", function () {
    MB.send({ cmd: "sleepInactiveTabs" });
  });

  confirmButton($("clear-data"), "settings.privacy.clearConfirm", function () {
    MB.send({ cmd: "clearBrowsingData" });
  });

  confirmButton($("reset"), "settings.about.resetConfirm", function () {
    MB.send({ cmd: "resetConfig" });
    toast(MB.t("settings.saved"));
  });

  // About section (static info).
  $("about-version").textContent = MB.meta.version || "";
  $("about-repo").textContent = (MB.meta.repository || "").replace(/^https?:\/\//, "");
  $("about-repo").href = MB.meta.repository || "#";
  $("about-page").href = (MB.meta.pages && MB.meta.pages.about) || "#";
  $("about-page-label").textContent = MB.t("about.title");
  var lang = $("language");
  var opt = document.createElement("option");
  opt.value = MB.meta.language || "en";
  opt.textContent = MB.meta.languageName || "English";
  lang.appendChild(opt);

  // ------------------------------------------------------------------
  // Messages from Rust
  // ------------------------------------------------------------------

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "cleared") {
      toast(MB.t(msg.ok ? "settings.privacy.cleared" : "settings.privacy.clearFailed"));
      return;
    }
    if (msg.type !== "state") return;
    config = msg.config;
    MB.applyAppearance(config.appearance);
    renderAccent();
    renderBindings();
    renderSearch();
    $("restart-hint").hidden = !msg.restartRequired;
    var s = msg.stats;
    $("tab-status").textContent = MB.t("settings.performance.status", { awake: s.awake, sleeping: s.sleeping });
    $("blocked-count").textContent = MB.t("settings.privacy.blockedCount", { count: s.blocked });
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  MB.send({ cmd: "getState" });
})();
