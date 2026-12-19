// About page: version, license and a simple resource summary.
(function () {
  "use strict";

  var MB = window.MB;
  var meta = MB.meta;
  var $ = function (id) { return document.getElementById(id); };

  document.title = MB.t("about.title");
  MB.applyI18n();
  $("title").textContent = MB.t("about.title");
  $("version").textContent = MB.t("about.version", { version: meta.version || "" });
  $("license").textContent = MB.t("about.license");
  $("repo").href = meta.repository || "#";
  $("settings-link").href = (meta.pages && meta.pages.settings) || "#";
  $("stat-engine").textContent = MB.t("about.engines." + (meta.platform || "linux"));

  window.mbReceive = function (msg) {
    if (!msg || msg.type !== "state") return;
    MB.applyAppearance(msg.appearance);
    var s = msg.stats;
    $("stat-tabs").textContent = s.tabs;
    $("stat-awake").textContent = s.awake;
    $("stat-sleeping").textContent = s.sleeping;
    $("stat-blocked").textContent = s.blocked;
    $("stat-saver").textContent = MB.t(s.memorySaver ? "about.on" : "about.off");
  };

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) MB.send({ cmd: "getState" });
  });

  MB.send({ cmd: "getState" });
})();
