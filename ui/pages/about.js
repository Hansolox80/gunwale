// About page: version, engine, live tab counts, Memory Saver and update check.
(function () {
  "use strict";

  var MB = window.MB;
  var meta = MB.meta;
  var $ = function (id) { return document.getElementById(id); };

  var stats = null;
  var update = { stage: "idle" }; // the last "updateStatus" from Rust
  var updateWait = MB.steady();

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
    updateBtn.hidden = !!meta.fromStore || !!meta.otherProfile;
    if (updateBtn.hidden) {
      $("about-update-status").textContent = MB.t(meta.fromStore ? "about.updatesFromStore" : "about.updatesFromMain");
      return;
    }
    var found = update.available;
    var results = { checking: "checkingUpdates", upToDate: "upToDate", checkFailed: "updateError" };
    updateBtn.disabled = update.stage === "checking";
    updateBtn.classList.toggle("primary", !!found);
    updateBtn.textContent = MB.t(found ? "about.viewUpdate" : "about.checkUpdates");
    $("about-update-status").textContent = found && update.stage !== "checking"
      ? MB.t("about.updateAvailable", { name: found.name })
      : results[update.stage] ? MB.t("about." + results[update.stage]) : "";
  }

  function render() {
    document.title = MB.t("about.title");
    $("version").textContent = (meta.displayVersion || meta.version || "") + (meta.codename ? " (" + meta.codename + ")" : "") + (meta.build ? " · " + meta.build : "");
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
    MB.send({ cmd: update.available ? "showUpdate" : "checkForUpdates" });
  });

  window.mbOnLocaleChange = render;

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
    } else if (msg.type === "updateStatus") {
      updateWait[msg.stage === "checking" ? "wait" : "done"](function () {
        update = msg;
        renderUpdate();
      }, 0);
    } else if (msg.type === "state") {
      MB.applyAppearance(msg.appearance);
      if (msg.update) {
        update = msg.update;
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
