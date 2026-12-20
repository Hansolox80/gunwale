// "Page not found" for unknown internal addresses.
(function () {
  "use strict";

  var MB = window.MB;

  function renderText() {
    document.title = MB.t("notFound.title");
    document.getElementById("message").textContent = MB.t("notFound.message");
  }

  MB.applyI18n();
  renderText();
  document.getElementById("home").href = (MB.meta.pages && MB.meta.pages.newtab) || "#";
  window.mbOnLocaleChange = renderText;

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }
    if (msg.type === "state" && msg.appearance) {
      MB.applyAppearance(msg.appearance);
    }
  };

  MB.send({ cmd: "getState" });
})();
