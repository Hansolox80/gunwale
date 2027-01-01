// Navigation error page: what went wrong, what to try, and network checks on request.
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
    file: null,
  };

  var CATEGORY_SPECS = {
    dns: { title: "errorPage.dnsHeadline", body: "errorPage.dnsSubtitle", icon: "broken-link", tips: true, back: false, diag: true },
    offline: { title: "errorPage.offlineTitle", body: "errorPage.offlineBody", icon: "offline", tips: true, back: false, diag: true },
    timeout: { title: "errorPage.timeoutTitle", body: "errorPage.timeoutBody", icon: "timeout", tips: true, back: false, diag: true },
    cert: { title: "errorPage.certTitle", body: "errorPage.certBody", icon: "cert", tips: false, back: true, diag: true },
    ad_redirect: { title: "errorPage.adRedirectTitle", body: "errorPage.adRedirectBody", icon: "ad_redirect", tips: false, back: true, diag: false },
    blocked: { title: "errorPage.blockedTitle", body: "errorPage.blockedBody", icon: "broken-link", tips: false, back: true, diag: false },
    scheme: { title: "errorPage.schemeTitle", body: "errorPage.schemeBody", icon: "broken-link", tips: false, back: true, diag: false },
    redirect: { title: "errorPage.redirectTitle", body: "errorPage.redirectBody", icon: "broken-link", tips: false, back: true, diag: false },
    crashed: { title: "errorPage.crashedTitle", body: "errorPage.crashedBody", icon: "broken-link", tips: false, back: true, diag: false },
    memory: { title: "errorPage.memoryTitle", body: "errorPage.memoryBody", icon: "broken-link", tips: false, back: true, diag: false },
    no_sound: { title: "errorPage.noSoundTitle", body: "errorPage.noSoundBody", icon: "broken-link", tips: false, back: true, diag: false },
    http_blocked: { title: "errorPage.httpBlockedTitle", body: "errorPage.httpBlockedBody", icon: "cert", tips: false, back: true, diag: false },
    refused: { title: "errorPage.refusedTitle", body: "errorPage.refusedBody", icon: "broken-link", tips: false, back: true, diag: false },
    http: { title: "errorPage.httpTitle", body: "errorPage.httpBody", icon: "broken-link", tips: false, back: true, diag: false },
    file: { title: "errorPage.fileTitle", body: "errorPage.fileOther", icon: "file", tips: false, back: true, diag: false },
    damaged: { title: "errorPage.damagedTitle", body: "errorPage.damagedBody", icon: "file", tips: false, back: true, diag: false },
    conn: { title: "errorPage.connTitle", body: "errorPage.connBody", icon: "broken-link", tips: true, back: false, diag: true },
  };

  // What a file of this computer is, once Rust has looked into it.
  var FILE_BODIES = {
    office: "errorPage.fileOffice",
    archive: "errorPage.fileArchive",
    media: "errorPage.fileMedia",
    program: "errorPage.fileProgram",
    missing: "errorPage.fileMissing",
  };

  function inferCategory(code, isAdRedirect) {
    if (isAdRedirect) return "ad_redirect";
    var c = String(code || "").toUpperCase();
    if (!c) return "conn";
    if (c.indexOf("DISCONNECTED") !== -1 || c.indexOf("OFFLINE") !== -1) return "offline";
    if (c.indexOf("NAME_NOT_RESOLVED") !== -1 || c.indexOf("DNS") !== -1) return "dns";
    if (c.indexOf("TIMED_OUT") !== -1 || c.indexOf("TIMEOUT") !== -1) return "timeout";
    if (c.indexOf("CERT") !== -1 || c.indexOf("SSL") !== -1 || c.indexOf("TLS") !== -1) return "cert";
    if (c.indexOf("UNSAFE_PORT") !== -1 || c.indexOf("ADDRESS_INVALID") !== -1) return "blocked";
    if (c.indexOf("URL_SCHEME") !== -1) return "scheme";
    if (c.indexOf("CRASHED") !== -1) return "crashed";
    if (c.indexOf("OUT_OF_MEMORY") !== -1) return "memory";
    if (c.indexOf("NO_SOUND") !== -1) return "no_sound";
    if (c.indexOf("HTTP_BLOCKED") !== -1) return "http_blocked";
    if (c.indexOf("BLOCKED_BY_RESPONSE") !== -1) return "refused";
    if (c.indexOf("HTTP ERROR") === 0) return "http";
    if (c.indexOf("UNSAFE_REDIRECT") !== -1) return "redirect";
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

  // Writes a translation that contains {host}, with the host in bold, without innerHTML.
  function renderHost(el, key, host) {
    var parts = MB.t(key).split("{host}");
    el.textContent = parts[0];
    if (parts.length < 2) return;
    var strong = document.createElement("strong");
    strong.textContent = host;
    el.append(strong, parts[1]);
  }

  function addDiagRow(list, ok, text) {
    var svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("class", "icon");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("aria-hidden", "true");
    var path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", ok ? "M3.2 8.4 6.5 11.7 12.8 4.6" : "m4.5 4.5 7 7M11.5 4.5l-7 7");
    svg.appendChild(path);
    var li = document.createElement("li");
    li.className = ok ? "ok" : "fail";
    li.append(svg, text);
    list.appendChild(li);
  }

  function renderDiagnostics() {
    var box = $("err-diag-box");
    var list = $("err-diag-list");
    var diagBtn = $("btn-diag");
    diagBtn.disabled = state.diagRunning;
    diagBtn.textContent = MB.t(state.diagRunning ? "errorPage.runningDiagnostics" : "errorPage.runDiagnostics");
    var d = state.diagResult;
    box.hidden = !d;
    if (!d) return;

    list.textContent = "";
    addDiagRow(list, !!d.networkOk, MB.t(d.networkOk ? "errorPage.diagNetworkOk" : "errorPage.diagNetworkFail"));
    addDiagRow(list, !!d.dnsOk, d.dnsOk
      ? MB.t("errorPage.diagDnsOk", { ips: (d.dnsIps || []).join(", ") })
      : MB.t("errorPage.diagDnsFail", { host: d.host || state.host }));
    var tcpOk = !!d.tcpOk && typeof d.latencyMs === "number";
    addDiagRow(list, tcpOk, tcpOk
      ? MB.t("errorPage.diagTcpOk", { ms: d.latencyMs })
      : MB.t("errorPage.diagTcpFail", { port: d.port || 443 }));
  }

  function renderProxyTips() {
    $("err-proxy-panel").hidden = !state.proxyTipsOpen;
    $("btn-proxy-tips").setAttribute("aria-expanded", String(state.proxyTipsOpen));
  }

  function render() {
    var cat = normalizeCategory(state.category, state.code, state.isAdRedirect);
    var spec = CATEGORY_SPECS[cat];
    var host = state.host || MB.hostOf(state.url) || state.url || "";

    document.title = MB.t("errorPage.pageTitle");
    MB.applyI18n();
    $("error-root").dataset.category = cat;
    document.querySelectorAll("[data-err-icon]").forEach(function (svg) {
      svg.toggleAttribute("hidden", svg.dataset.errIcon !== spec.icon);
    });

    $("err-title").textContent = MB.t(spec.title);
    renderHost($("err-body"), spec.body, host);

    $("err-tips").hidden = !spec.tips;
    $("err-tip-typo").hidden = !host || cat !== "dns";
    $("err-tip-typo").textContent = MB.t("errorPage.tipTypo", { host: host });
    renderProxyTips();

    var hasClean = !!state.cleanTargetUrl;
    var cleanHost = state.cleanTargetHost || MB.hostOf(state.cleanTargetUrl) || state.cleanTargetUrl;
    $("err-clean-box").hidden = !hasClean;
    $("err-clean-host").hidden = !hasClean;
    if (hasClean) {
      renderHost($("err-clean-host"), "errorPage.cleanTarget", cleanHost);
      $("btn-clean").textContent = MB.t("errorPage.goToCleanTarget");
      $("btn-clean").title = state.cleanTargetUrl;
    }

    var file = cat === "file" ? state.file || {} : null;
    if (file && FILE_BODIES[file.kind]) renderHost($("err-body"), FILE_BODIES[file.kind], host);
    if (file && file.kind === "missing") $("err-title").textContent = MB.t("errorPage.fileMissingTitle");
    $("err-body").style.visibility = file && !file.kind ? "hidden" : "";
    $("err-file-box").hidden = !file || !file.kind || file.kind === "missing";
    $("btn-file-open").hidden = !file || file.kind === "program";
    $("btn-file-folder").classList.toggle("primary", !!file && file.kind === "program");
    var isText = !!file && typeof file.text === "string";
    $("error-root").hidden = isText;
    $("file-text").hidden = !isText;
    if (cat === "file" || cat === "damaged") document.title = host;

    $("btn-retry").hidden = cat === "scheme" || !!file; // it can only fail again
    $("btn-retry").classList.toggle("primary", !hasClean);
    $("btn-back").hidden = !spec.back;
    $("btn-allow-fallback").hidden = !(state.isAdRedirect && !hasClean);
    $("btn-diag").hidden = !spec.diag;
    $("err-code").textContent = state.code;
    $("err-code").hidden = !state.code || !!file;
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
      renderDiagnostics();
      return;
    }
    if (msg.type === "fileState") {
      state.file = msg;
      if (typeof msg.text === "string") {
        $("file-lines").textContent = msg.text;
        msg.text = "";
        $("file-more").hidden = !msg.more;
      }
      render();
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

  window.mbReceive = handleMessage;
  window.mbOnLocaleChange = render;

  $("btn-retry").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "retry" });
  });
  $("btn-file-open").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "openFile" });
  });
  $("btn-file-folder").addEventListener("click", function () {
    MB.send({ cmd: "errorPageAction", action: "revealFile" });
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
    renderProxyTips();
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
