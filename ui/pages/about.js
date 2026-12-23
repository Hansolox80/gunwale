// About page: version, engine, live tab counts, Memory Saver and update check.
(function () {
  "use strict";

  var MB = window.MB;
  var meta = MB.meta;
  var $ = function (id) { return document.getElementById(id); };

  var stats = null;
  var update = { status: "idle", version: "" };

  var saver = $("stat-saver-toggle");
  var updateBtn = $("about-check-updates");

  function renderStats() {
    saver.disabled = !stats;
    if (!stats) return;
    saver.checked = !!stats.memorySaver;
    ["tabs", "awake", "sleeping", "blocked"].forEach(function (key) {
      $("stat-" + key).textContent = Number(stats[key] || 0).toLocaleString(meta.language);
    });
  }

  // The button names the next action, the text beside it the last result.
  function renderUpdate() {
    var available = update.status === "available";
    var results = { checking: "checkingUpdates", upToDate: "upToDate", error: "updateError" };
    updateBtn.disabled = update.status === "checking";
    updateBtn.classList.toggle("primary", available);
    updateBtn.textContent = MB.t(available ? "about.viewUpdate" : "about.checkUpdates");
    $("about-update-status").textContent = available
      ? MB.t("about.updateAvailable", { version: update.version.replace(/^v/, "") })
      : results[update.status] ? MB.t("about." + results[update.status]) : "";
  }

  function render() {
    document.title = MB.t("about.title");
    $("version").textContent = (meta.displayVersion || meta.version || "") + (meta.codename ? " (" + meta.codename + ")" : "");
    $("version").title = meta.version || "";
    $("stat-engine").textContent = MB.t("about.engines." + (meta.platform || "linux"));
    renderStats();
    renderUpdate();
  }

  saver.addEventListener("change", function () {
    stats.memorySaver = saver.checked;
    MB.send({ cmd: "setMemorySaver", enabled: saver.checked });
  });

  updateBtn.addEventListener("click", function () {
    if (update.status === "available") {
      MB.send({ cmd: "openUpdateRelease" });
      return;
    }
    update = { status: "checking", version: "" };
    renderUpdate();
    MB.send({ cmd: "checkForUpdates" });
  });

  window.mbOnLocaleChange = render;

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
    } else if (msg.type === "updateStatus") {
      var version = msg.version || (msg.info && msg.info.version) || "";
      var status = { "up-to-date": "upToDate", notModified: "upToDate" }[msg.status] || msg.status;
      update = version && status !== "checking"
        ? { status: "available", version: version }
        : { status: status, version: "" };
      renderUpdate();
    } else if (msg.type === "state") {
      MB.applyAppearance(msg.appearance);
      if (msg.update && msg.update.version) {
        update = { status: "available", version: msg.update.version };
        renderUpdate();
      }
      stats = msg.stats || stats;
      renderStats();
    }
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  MB.applyI18n();
  render();
  var pages = meta.pages || {};
  $("repo").href = meta.repository || "#";
  $("settings-link").href = pages.settings || "#";
  $("btn-stats").href = pages.stats || "#";
  MB.send({ cmd: "getState" });
})();
