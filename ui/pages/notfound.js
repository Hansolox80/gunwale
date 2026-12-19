// "Page not found" for unknown internal addresses.
(function () {
  "use strict";
  var MB = window.MB;
  document.title = MB.t("notFound.title");
  MB.applyI18n();
  document.getElementById("message").textContent = MB.t("notFound.message");
  document.getElementById("home").href = (MB.meta.pages && MB.meta.pages.newtab) || "#";
})();
