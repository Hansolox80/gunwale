// About page: version, license, live resource summary, Memory Saver toggle & update check.
(function () {
  "use strict";

  var MB = window.MB;
  var meta = MB.meta;
  var $ = function (id) { return document.getElementById(id); };

  var lastMemorySaver = null;
  var updateState = { status: "idle", version: "" };

  var saverToggle = $("stat-saver-toggle");
  var saverLabel = $("stat-saver-label");
  var updateBtn = $("about-check-updates");
  var updateLabel = $("about-check-updates-label");

  function renderMemorySaver() {
    if (lastMemorySaver === null) {
      saverToggle.disabled = true;
      saverToggle.setAttribute("aria-checked", "false");
      saverToggle.classList.remove("is-on");
      saverLabel.textContent = "–";
      return;
    }
    saverToggle.disabled = false;
    saverToggle.setAttribute("aria-checked", lastMemorySaver ? "true" : "false");
    saverToggle.classList.toggle("is-on", lastMemorySaver);
    saverLabel.textContent = MB.t(lastMemorySaver ? "about.on" : "about.off");
  }

  function renderUpdateButton() {
    updateBtn.disabled = updateState.status === "checking";
    updateBtn.classList.toggle("update-ready", updateState.status === "available");
    updateBtn.classList.toggle("update-ok", updateState.status === "upToDate");
    updateBtn.classList.toggle("update-err", updateState.status === "error");

    if (updateState.status === "checking") {
      updateLabel.textContent = MB.t("about.checkingUpdates");
    } else if (updateState.status === "available") {
      var ver = updateState.version || "";
      updateLabel.textContent = MB.t("about.updateAvailable", {
        version: ver && ver.charAt(0) !== "v" ? "v" + ver : ver,
      });
    } else if (updateState.status === "upToDate") {
      updateLabel.textContent = MB.t("about.upToDate");
    } else if (updateState.status === "error") {
      updateLabel.textContent = MB.t("about.updateError");
    } else {
      updateLabel.textContent = MB.t("about.checkUpdates");
    }
  }

  function renderText() {
    document.title = MB.t("about.title");
    $("title").textContent = MB.t("about.title");
    var displayVer = meta.displayVersion || meta.version || "";
    var verText = MB.t("about.version", { version: displayVer });
    if (meta.codename) {
      verText += " · " + meta.codename;
    }
    var verEl = $("version");
    verEl.textContent = verText;
    if (meta.version) {
      verEl.title = meta.version;
    } else {
      verEl.removeAttribute("title");
    }
    $("license").textContent = MB.t("about.license");
    $("stat-engine").textContent = MB.t("about.engines." + (meta.platform || "linux"));
    renderMemorySaver();
    renderUpdateButton();
  }

  saverToggle.addEventListener("click", function () {
    if (lastMemorySaver === null) return;
    var next = !lastMemorySaver;
    lastMemorySaver = next;
    renderMemorySaver();
    MB.send({ cmd: "setMemorySaver", enabled: next });
  });

  updateBtn.addEventListener("click", function () {
    if (updateState.status === "checking") return;
    if (updateState.status === "available") {
      MB.send({ cmd: "openUpdateRelease" });
      return;
    }
    updateState = { status: "checking", version: "" };
    renderUpdateButton();
    MB.send({ cmd: "checkForUpdates" });
  });

  MB.applyI18n();
  renderText();
  $("repo").href = meta.repository || "#";
  $("settings-link").href = (meta.pages && meta.pages.settings) || "#";
  $("btn-stats").href = (meta.pages && meta.pages.stats) || "#";
  window.mbOnLocaleChange = renderText;

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }
    if (msg.type === "updateStatus") {
      var st = msg.status || "";
      var availVer = msg.version || (msg.info && msg.info.version) || "";
      if (st === "checking") {
        updateState = { status: "checking", version: "" };
      } else if (st === "available" || st === "updateAvailable" || availVer) {
        updateState = { status: "available", version: availVer };
      } else if (st === "upToDate" || st === "up-to-date" || st === "notModified") {
        updateState = { status: "upToDate", version: "" };
      } else if (st === "error") {
        updateState = { status: "error", version: "" };
      } else {
        updateState = { status: "idle", version: "" };
      }
      renderUpdateButton();
      return;
    }
    if (msg.type !== "state") return;
    MB.applyAppearance(msg.appearance);
    if (msg.update && msg.update.version) {
      updateState = { status: "available", version: msg.update.version };
      renderUpdateButton();
    }
    var s = msg.stats;
    if (!s) return;
    lastMemorySaver = !!s.memorySaver;
    $("stat-tabs").textContent = s.tabs;
    $("stat-awake").textContent = s.awake;
    $("stat-sleeping").textContent = s.sleeping;
    $("stat-blocked").textContent = s.blocked;
    renderMemorySaver();
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  MB.send({ cmd: "getState" });
})();
