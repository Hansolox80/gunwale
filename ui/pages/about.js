// About page: version, license and a simple resource summary.
(function () {
  "use strict";

  var MB = window.MB;
  var meta = MB.meta;
  var $ = function (id) { return document.getElementById(id); };
  var lastMemorySaver = null;

  function renderText() {
    document.title = MB.t("about.title");
    $("title").textContent = MB.t("about.title");
    $("version").textContent = MB.t("about.version", { version: meta.version || "" });
    $("license").textContent = MB.t("about.license");
    $("stat-engine").textContent = MB.t("about.engines." + (meta.platform || "linux"));
    if (lastMemorySaver !== null) {
      $("stat-saver").textContent = MB.t(lastMemorySaver ? "about.on" : "about.off");
    }
  }

  MB.applyI18n();
  renderText();
  $("repo").href = meta.repository || "#";
  $("settings-link").href = (meta.pages && meta.pages.settings) || "#";
  window.mbOnLocaleChange = renderText;

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }
    if (msg.type !== "state") return;
    MB.applyAppearance(msg.appearance);
    var s = msg.stats;
    if (!s) return;
    lastMemorySaver = !!s.memorySaver;
    $("stat-tabs").textContent = s.tabs;
    $("stat-awake").textContent = s.awake;
    $("stat-sleeping").textContent = s.sleeping;
    $("stat-blocked").textContent = s.blocked;
    $("stat-saver").textContent = MB.t(lastMemorySaver ? "about.on" : "about.off");
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  MB.send({ cmd: "getState" });
})();
