// HTTPS-Only interstitial shown when upgrading an http:// page fails.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };
  var targetUrl = "";
  var targetHost = "";

  // The name of the site that lacks the encrypted connection: the page inside a view-source: address.
  function hostOfTarget(url) {
    var inner = /^view-source:/i.test(url) ? url.replace(/^view-source:/i, "") : url;
    return MB.hostOf(inner) || MB.hostOf(url) || url;
  }

  function readParams() {
    var params = new URLSearchParams(location.search || "");
    targetUrl = params.get("url") || "";
    targetHost = hostOfTarget(targetUrl);
  }

  function renderText() {
    document.title = MB.t("httpsWarning.title");
    MB.applyI18n();
    $("https-subtitle").textContent = MB.t("httpsWarning.subtitle", { host: targetHost });
    $("https-target").textContent = targetUrl;
  }

  readParams();
  renderText();
  window.mbOnLocaleChange = renderText;

  $("https-back").addEventListener("click", function () {
    MB.send({ cmd: "httpsWarningAction", action: "back", url: targetUrl });
  });
  $("https-once").addEventListener("click", function () {
    MB.send({ cmd: "httpsWarningAction", action: "continueOnce", url: targetUrl });
  });
  $("https-allow").addEventListener("click", function () {
    MB.send({ cmd: "httpsWarningAction", action: "allowSite", url: targetUrl });
  });

  window.mbReceive = function (msg) {
    if (!msg) return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }
    if (msg.type === "state") {
      if (msg.appearance) MB.applyAppearance(msg.appearance);
      if (msg.targetUrl) {
        targetUrl = msg.targetUrl;
        targetHost = hostOfTarget(targetUrl);
        renderText();
      }
    }
  };

  MB.send({ cmd: "getState" });
})();
