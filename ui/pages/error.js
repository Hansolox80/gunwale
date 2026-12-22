// Native open-canvas navigation error page with on-demand network diagnostics.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };
  var SVG_NS = "http://www.w3.org/2000/svg";

  var state = {
    url: "",
    host: "",
    code: "",
    category: "conn",
    cleanTargetUrl: "",
    cleanTargetHost: "",
    isAdRedirect: false,
    proxyTipsOpen: false,
    diagRunning: false,
    diagResult: null,
  };

  var CATEGORY_SPECS = {
    dns: { title: "errorPage.dnsHeadline", body: "errorPage.dnsSubtitle", icon: "broken-link", tips: true, back: false, diag: true },
    offline: { title: "errorPage.offlineTitle", body: "errorPage.offlineBody", icon: "offline", tips: true, back: false, diag: true },
    timeout: { title: "errorPage.timeoutTitle", body: "errorPage.timeoutBody", icon: "timeout", tips: true, back: false, diag: true },
    cert: { title: "errorPage.certTitle", body: "errorPage.certBody", icon: "cert", tips: false, back: true, diag: true },
    ad_redirect: { title: "errorPage.adRedirectTitle", body: "errorPage.adRedirectBody", icon: "ad_redirect", tips: false, back: true, diag: false },
    conn: { title: "errorPage.connTitle", body: "errorPage.connBody", icon: "broken-link", tips: true, back: false, diag: true },
  };

  function inferCategory(code, isAdRedirect) {
    if (isAdRedirect) return "ad_redirect";
    var c = String(code || "").toUpperCase();
    if (!c) return "conn";
    if (c.indexOf("DISCONNECTED") !== -1 || c.indexOf("OFFLINE") !== -1) return "offline";
    if (c.indexOf("NAME_NOT_RESOLVED") !== -1 || c.indexOf("DNS") !== -1) return "dns";
    if (c.indexOf("TIMED_OUT") !== -1 || c.indexOf("TIMEOUT") !== -1) return "timeout";
    if (c.indexOf("CERT") !== -1 || c.indexOf("SSL") !== -1 || c.indexOf("TLS") !== -1) return "cert";
    if (c.indexOf("BLOCKED_BY_CLIENT") !== -1 || c.indexOf("AD_REDIRECT") !== -1) return "ad_redirect";
    return "conn";
  }

  function normalizeCategory(raw, code, isAdRedirect) {
    var key = typeof raw === "string" ? raw.trim().toLowerCase() : "";
    if (key === "adredirect" || key === "ad-redirect") key = "ad_redirect";
    if (Object.prototype.hasOwnProperty.call(CATEGORY_SPECS, key)) return key;
    return inferCategory(code, isAdRedirect);
  }

  function readQueryFallback() {
    var params = new URLSearchParams(location.search || "");
    var url = params.get("url") || "";
    var code = params.get("code") || "";
    var clean = params.get("cleanTargetUrl") || params.get("clean") || "";
    var isAd = params.get("isAdRedirect") === "1" || params.get("isAdRedirect") === "true";
    if (url) {
      state.url = url;
      state.host = MB.hostOf(url) || url;
    }
    if (code) state.code = code;
    if (clean) {
      state.cleanTargetUrl = clean;
      state.cleanTargetHost = params.get("cleanTargetHost") || MB.hostOf(clean) || clean;
    }
    state.isAdRedirect = isAd;
    state.category = normalizeCategory(params.get("category") || "", code, isAd);
  }

  // Safely interpolate `{host}` as text + optional <strong>host</strong> + text without innerHTML.
  function renderHostTemplate(el, key, host, useStrong) {
    while (el.firstChild) el.removeChild(el.firstChild);
    var template = MB.t(key);
    var marker = "{host}";
    var idx = template.indexOf(marker);
    if (idx === -1) {
      el.appendChild(document.createTextNode(template));
      return;
    }
    var before = template.slice(0, idx);
    var after = template.slice(idx + marker.length);
    if (before) el.appendChild(document.createTextNode(before));
    if (host) {
      if (useStrong) {
        var strong = document.createElement("strong");
        strong.textContent = host;
        el.appendChild(strong);
      } else {
        el.appendChild(document.createTextNode(host));
      }
    }
    if (after) el.appendChild(document.createTextNode(after));
  }

  function makeStatusIcon(ok) {
    var svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    var path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", ok ? "M3.2 8.4 6.5 11.7 12.8 4.6" : "M4 4l8 8M12 4l-8 8");
    svg.appendChild(path);
    return svg;
  }

  function appendDiagRow(list, ok, text) {
    var li = document.createElement("li");
    li.className = "error-diag-row " + (ok ? "is-ok" : "is-fail");
    var iconWrap = document.createElement("span");
    iconWrap.className = "error-diag-icon";
    iconWrap.appendChild(makeStatusIcon(ok));
    var textEl = document.createElement("span");
    textEl.className = "error-diag-text";
    textEl.textContent = text;
    li.appendChild(iconWrap);
    li.appendChild(textEl);
    list.appendChild(li);
  }

  function renderDiagnostics() {
    var box = $("err-diag-box");
    var list = $("err-diag-list");
    var diagBtn = $("btn-diag");
    if (diagBtn) {
      diagBtn.disabled = state.diagRunning;
      diagBtn.textContent = MB.t(state.diagRunning ? "errorPage.runningDiagnostics" : "errorPage.runDiagnostics");
    }
    if (!box || !list) return;
    if (!state.diagResult) {
      box.hidden = true;
      return;
    }
    while (list.firstChild) list.removeChild(list.firstChild);

    var d = state.diagResult;
    var host = d.host || state.host || MB.hostOf(state.url) || state.url || "";
    var port = d.port || 443;
    var ips = Array.isArray(d.dnsIps) ? d.dnsIps.join(", ") : "";

    appendDiagRow(list, !!d.networkOk, MB.t(d.networkOk ? "errorPage.diagNetworkOk" : "errorPage.diagNetworkFail"));
    appendDiagRow(
      list,
      !!d.dnsOk,
      d.dnsOk
        ? MB.t("errorPage.diagDnsOk", { ips: ips })
        : MB.t("errorPage.diagDnsFail", { host: host })
    );
    appendDiagRow(
      list,
      !!d.tcpOk,
      d.tcpOk && typeof d.latencyMs === "number"
        ? MB.t("errorPage.diagTcpOk", { ms: d.latencyMs })
        : MB.t("errorPage.diagTcpFail", { port: port })
    );
    box.hidden = false;
  }

  function render() {
    var cat = normalizeCategory(state.category, state.code, state.isAdRedirect);
    var spec = CATEGORY_SPECS[cat] || CATEGORY_SPECS.conn;
    var host = state.host || MB.hostOf(state.url) || state.url || "";

    document.title = MB.t("errorPage.pageTitle");
    MB.applyI18n();

    var root = $("error-root");
    if (root) root.dataset.category = cat;

    document.querySelectorAll("[data-err-icon]").forEach(function (svg) {
      svg.hidden = svg.dataset.errIcon !== spec.icon;
    });

    $("err-title").textContent = MB.t(spec.title, { host: host });
    renderHostTemplate($("err-body"), spec.body, host, cat === "dns" || cat === "timeout" || cat === "cert" || cat === "conn");

    var tipsSection = $("err-tips");
    var tipTypo = $("err-tip-typo");
    var proxyBtn = $("btn-proxy-tips");
    var proxyPanel = $("err-proxy-panel");
    if (tipsSection) {
      tipsSection.hidden = !spec.tips;
      if (tipTypo) {
        if (host) {
          tipTypo.hidden = false;
          renderHostTemplate(tipTypo, "errorPage.tipTypo", host, false);
        } else {
          tipTypo.hidden = true;
        }
      }
      if (proxyBtn) proxyBtn.setAttribute("aria-expanded", state.proxyTipsOpen ? "true" : "false");
      if (proxyPanel) proxyPanel.hidden = !state.proxyTipsOpen;
    }

    var hasClean = !!state.cleanTargetUrl;
    var cleanHost = state.cleanTargetHost || MB.hostOf(state.cleanTargetUrl) || state.cleanTargetUrl;
    var cleanBox = $("err-clean-box");
    cleanBox.hidden = !hasClean;
    if (hasClean) {
      var cleanHostEl = $("err-clean-host");
      cleanHostEl.textContent = cleanHost;
      cleanHostEl.title = state.cleanTargetUrl;
      $("btn-clean").textContent = MB.t("errorPage.goToCleanTarget", { host: cleanHost });
    }

    var retryBtn = $("btn-retry");
    retryBtn.classList.toggle("primary", !hasClean);
    retryBtn.classList.toggle("outline", hasClean);

    var backBtn = $("btn-back");
    if (backBtn) backBtn.hidden = !spec.back;

    var allowFallback = $("btn-allow-fallback");
    if (allowFallback) allowFallback.hidden = !(state.isAdRedirect && !hasClean);

    var diagBtn = $("btn-diag");
    if (diagBtn) diagBtn.hidden = !spec.diag;

    var codeEl = $("err-code");
    if (state.code) {
      codeEl.textContent = state.code;
      codeEl.hidden = false;
    } else {
      codeEl.textContent = "";
      codeEl.hidden = true;
    }

    renderDiagnostics();
  }

  function handleMessage(msg) {
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "locale" && msg.strings) {
      MB.setLocale(msg.strings, msg.meta || {});
      return;
    }
    if (msg.type === "appearance") {
      MB.applyAppearance(msg.appearance || msg);
      return;
    }
    if (msg.type === "diagnosticsResult") {
      state.diagRunning = false;
      state.diagResult = msg;
      var box = $("err-diag-box");
      if (box) {
        box.classList.remove("mb-fade-enter");
        void box.offsetWidth;
        box.classList.add("mb-fade-enter");
      }
      renderDiagnostics();
      return;
    }
    if (msg.type === "networkSettingsOpened") {
      // Keep inline tips visible whether or not the OS settings app launched.
      return;
    }
    if (msg.type === "errorState" || msg.type === "state") {
      if (msg.appearance) MB.applyAppearance(msg.appearance);
      if (typeof msg.url === "string") state.url = msg.url;
      else if (typeof msg.targetUrl === "string") state.url = msg.targetUrl;
      if (typeof msg.host === "string" && msg.host) {
        state.host = msg.host;
      } else {
        state.host = MB.hostOf(state.url) || state.url;
      }
      if (typeof msg.code === "string") state.code = msg.code;
      if (typeof msg.isAdRedirect === "boolean") state.isAdRedirect = msg.isAdRedirect;
      if (typeof msg.cleanTargetUrl === "string") {
        state.cleanTargetUrl = msg.cleanTargetUrl;
      } else if ("cleanTargetUrl" in msg && !msg.cleanTargetUrl) {
        state.cleanTargetUrl = "";
      }
      if (typeof msg.cleanTargetHost === "string" && msg.cleanTargetHost) {
        state.cleanTargetHost = msg.cleanTargetHost;
      } else {
        state.cleanTargetHost = state.cleanTargetUrl ? (MB.hostOf(state.cleanTargetUrl) || state.cleanTargetUrl) : "";
      }
      state.category = normalizeCategory(msg.category, state.code, state.isAdRedirect);
      render();
    }
  }

  handleMessage.receive = handleMessage;
  window.mbPage = handleMessage;
  window.mbReceive = handleMessage;
  window.mbOnLocaleChange = render;

  $("btn-retry").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "retry" });
  });
  $("btn-back").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "back" });
  });
  $("btn-clean").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "openCleanTarget" });
  });
  $("btn-allow-once").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "allowOnce" });
  });
  $("btn-allow-fallback").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "allowOnce" });
  });
  $("btn-proxy-tips").addEventListener("click", function () {
    state.proxyTipsOpen = !state.proxyTipsOpen;
    var panel = $("err-proxy-panel");
    var btn = $("btn-proxy-tips");
    if (panel) panel.hidden = !state.proxyTipsOpen;
    if (btn) btn.setAttribute("aria-expanded", state.proxyTipsOpen ? "true" : "false");
  });
  $("btn-open-net").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "openNetworkSettings" });
  });
  $("btn-diag").addEventListener("click", function () {
    if (state.diagRunning) return;
    state.diagRunning = true;
    renderDiagnostics();
    MB.send({ cmd: "errorPageAction", action: "runDiagnostics" });
  });

  readQueryFallback();
  render();
  MB.send({ cmd: "ready" });
})();
