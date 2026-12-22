// Local Statistics Dashboard.
// 100% local, zero external libraries, pure CSS/SVG charts, zero idle GPU cost.
(function () {
  "use strict";

  var MB = window.MB;
  var $ = function (id) { return document.getElementById(id); };

  var VALID_RANGES = { today: true, "7d": true, "30d": true, all: true };
  var currentRange = "7d";
  var lastStats = null;
  var resetArmed = false;
  var lastFocused = null;

  var ENGINE_DISPLAY = {
    duckduckgo: "DuckDuckGo",
    google: "Google",
    brave: "Brave Search",
    startpage: "Startpage",
    bing: "Bing",
    kagi: "Kagi",
    ecosia: "Ecosia",
    yahoo: "Yahoo",
    yandex: "Yandex",
    qwant: "Qwant",
    custom: "Custom",
  };

  var CATEGORY_SPECS = [
    { key: "installers", aliases: ["installers", "executables", "apps"], i18n: "stats.catInstallers", cls: "cat-installers" },
    { key: "docs", aliases: ["docs", "documents"], i18n: "stats.catDocs", cls: "cat-docs" },
    { key: "images", aliases: ["images"], i18n: "stats.catImages", cls: "cat-images" },
    { key: "archives", aliases: ["archives"], i18n: "stats.catArchives", cls: "cat-archives" },
    { key: "media", aliases: ["media", "audioVideo", "video", "audio"], i18n: "stats.catMedia", cls: "cat-media" },
    { key: "other", aliases: ["other", "others"], i18n: "stats.catOther", cls: "cat-other" },
  ];

  // ------------------------------------------------------------------
  // Formatting & Safe Numeric Helpers
  // ------------------------------------------------------------------

  function num(v) {
    var n = Number(v);
    return Number.isFinite(n) && n > 0 ? n : 0;
  }

  function pickNum(obj, keys) {
    if (!obj || typeof obj !== "object") return 0;
    for (var i = 0; i < keys.length; i++) {
      var k = keys[i];
      if (obj[k] !== undefined && obj[k] !== null) {
        var n = Number(obj[k]);
        if (Number.isFinite(n)) return Math.max(0, n);
      }
    }
    return 0;
  }

  function localeCode() {
    return (MB.meta && MB.meta.language) || document.documentElement.lang || "en";
  }

  function fmtInt(n) {
    var v = Math.round(num(n));
    try {
      return new Intl.NumberFormat(localeCode()).format(v);
    } catch (_) {
      return String(v);
    }
  }

  function fmtDec(n, digits) {
    var v = num(n);
    try {
      return new Intl.NumberFormat(localeCode(), {
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
      }).format(v);
    } catch (_) {
      return v.toFixed(digits);
    }
  }

  function fmtAvg(n) {
    var v = num(n);
    if (v === 0) return "0";
    if (v < 10) return fmtDec(v, 1);
    return fmtInt(v);
  }

  function fmtBytes(bytes) {
    var b = num(bytes);
    if (b === 0) return "0 B";
    if (b < 1024) return fmtInt(b) + " B";
    if (b < 1024 * 1024) return fmtDec(b / 1024, 1) + " KB";
    if (b < 1024 * 1024 * 1024) return fmtDec(b / (1024 * 1024), 1) + " MB";
    return fmtDec(b / (1024 * 1024 * 1024), 2) + " GB";
  }

  function fmtRamBytes(bytes) {
    var b = num(bytes);
    if (b === 0) return "0 MB";
    if (b >= 1024 * 1024 * 1024) return fmtDec(b / (1024 * 1024 * 1024), 2) + " GB";
    return fmtDec(b / (1024 * 1024), 1) + " MB";
  }

  function fmtMb(bytes) {
    var b = num(bytes);
    if (b <= 0) return "–";
    return fmtDec(b / (1024 * 1024), 1) + " MB";
  }

  function fmtSpeed(bps) {
    var v = num(bps);
    if (v <= 0) return "–";
    if (v < 1024) return fmtInt(v) + " B/s";
    if (v < 1024 * 1024) return fmtDec(v / 1024, 1) + " KB/s";
    return fmtDec(v / (1024 * 1024), 2) + " MB/s";
  }

  function fmtSavedTime(secs) {
    var s = Math.round(num(secs));
    if (s <= 0) return "0s";
    if (s < 60) return s + "s";
    var mins = Math.floor(s / 60);
    var remS = s % 60;
    if (mins < 60) return remS > 0 ? mins + "m " + remS + "s" : mins + "m";
    var hrs = Math.floor(mins / 60);
    var remM = mins % 60;
    return remM > 0 ? hrs + "h " + remM + "m" : hrs + "h";
  }

  function fmtEnergyTime(secs) {
    var s = Math.round(num(secs));
    if (s <= 0) return "0m";
    if (s < 60) return "<1m";
    var mins = Math.floor(s / 60);
    if (mins < 60) return mins + "m";
    var hrs = Math.floor(mins / 60);
    var remM = mins % 60;
    return remM > 0 ? hrs + "h " + remM + "m" : hrs + "h";
  }

  function fmtShortDate(iso) {
    if (!iso || typeof iso !== "string") return "";
    var m = /^(\d{4})-(\d{2})-(\d{2})/.exec(iso);
    if (!m) return iso;
    try {
      var d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
      return new Intl.DateTimeFormat(localeCode(), { month: "short", day: "numeric" }).format(d);
    } catch (_) {
      return m[2] + "/" + m[3];
    }
  }

  function cancelLabel() {
    var lbl = MB.t("modal.cancel");
    if (lbl && lbl !== "modal.cancel") return lbl;
    var lang = localeCode().toLowerCase();
    return lang.indexOf("pt") === 0 ? "Cancelar" : "Cancel";
  }

  function engineDisplayName(raw) {
    if (!raw) return "–";
    var key = String(raw).trim();
    var lower = key.toLowerCase();
    if (Object.prototype.hasOwnProperty.call(ENGINE_DISPLAY, lower)) {
      return ENGINE_DISPLAY[lower];
    }
    return key.charAt(0).toUpperCase() + key.slice(1);
  }

  function clearNode(el) {
    while (el.firstChild) el.removeChild(el.firstChild);
  }

  function renderEmptyState(container) {
    clearNode(container);
    var p = document.createElement("div");
    p.className = "stats-empty";
    p.textContent = MB.t("stats.emptyList");
    container.appendChild(p);
  }

  // ------------------------------------------------------------------
  // Normalize payload defensively so missing fields never cause NaN
  // ------------------------------------------------------------------

  function normalizeStats(raw) {
    var s = raw && typeof raw === "object" ? raw : {};

    var adsBlocked = pickNum(s, ["adsBlocked", "ads_blocked"]);
    var trackersBlocked = pickNum(s, ["trackersBlocked", "trackers_blocked"]);
    var cosmeticHidden = pickNum(s, ["cosmeticHidden", "cosmetic_hidden"]);
    var totalBlocked = pickNum(s, ["totalBlocked", "total_blocked"]);
    if (totalBlocked === 0 && (adsBlocked + trackersBlocked + cosmeticHidden) > 0) {
      totalBlocked = adsBlocked + trackersBlocked + cosmeticHidden;
    }
    var paramsStripped = pickNum(s, ["paramsStripped", "trackingParamsStripped", "params_stripped"]);
    var httpsUpgrades = pickNum(s, ["httpsUpgrades", "https_upgrades"]);

    var dataSavedBytes = pickNum(s, ["dataSavedBytes", "estimatedDataSavedBytes", "data_saved_bytes"]);
    if (dataSavedBytes === 0 && totalBlocked > 0) {
      dataSavedBytes = totalBlocked * 42 * 1024;
    }

    var timeSavedSecs = pickNum(s, ["timeSavedSecs", "estimatedTimeSavedSecs", "time_saved_secs"]);
    if (timeSavedSecs === 0 && s.timeSavedMs) {
      timeSavedSecs = num(s.timeSavedMs) / 1000;
    }
    if (timeSavedSecs === 0 && totalBlocked > 0) {
      timeSavedSecs = totalBlocked * 0.05;
    }

    var tabsSlept = pickNum(s, ["tabsSlept", "tabs_slept"]);
    var memorySavedBytes = pickNum(s, ["memorySavedBytes", "ramSavedBytes", "memory_saved_bytes"]);

    var pageVisits = pickNum(s, ["pageVisits", "visits", "page_visits"]);
    var searches = pickNum(s, ["searches", "totalSearches", "total_searches"]);

    var dailyRaw = Array.isArray(s.daily) ? s.daily : [];
    var daily = dailyRaw.map(function (d) {
      var visitsVal = pickNum(d, ["visits", "pageVisits", "page_visits"]);
      var blockedVal = pickNum(d, ["blocked", "totalBlocked", "adsBlocked"]);
      var searchesVal = pickNum(d, ["searches"]);
      return {
        date: String((d && (d.date || d.day)) || ""),
        visits: visitsVal,
        blocked: blockedVal,
        searches: searchesVal,
      };
    });

    var daysSpan = pickNum(s, ["days", "dayCount", "activeDays"]);
    if (daysSpan <= 0) {
      if (currentRange === "today") daysSpan = 1;
      else if (daily.length > 0) daysSpan = daily.length;
      else daysSpan = 1;
    }
    var avgPerDay = pickNum(s, ["avgVisitsPerDay", "avgPagesPerDay", "avgPerDay"]);
    if (avgPerDay === 0 && (pageVisits + searches) > 0) {
      avgPerDay = (pageVisits + searches) / Math.max(1, daysSpan);
    }

    // Time of day: accept object { night, morning, afternoon, evening }, 4-elem array, or 24-hour array
    var tod = { night: 0, morning: 0, afternoon: 0, evening: 0 };
    var todRaw = s.timeOfDay || s.time_of_day;
    if (Array.isArray(todRaw)) {
      if (todRaw.length === 24) {
        for (var h = 0; h < 24; h++) {
          var v = num(todRaw[h]);
          if (h < 6) tod.night += v;
          else if (h < 12) tod.morning += v;
          else if (h < 18) tod.afternoon += v;
          else tod.evening += v;
        }
      } else if (todRaw.length >= 4) {
        tod.night = num(todRaw[0]);
        tod.morning = num(todRaw[1]);
        tod.afternoon = num(todRaw[2]);
        tod.evening = num(todRaw[3]);
      }
    } else if (todRaw && typeof todRaw === "object") {
      tod.night = pickNum(todRaw, ["night", "lateNight"]);
      tod.morning = pickNum(todRaw, ["morning"]);
      tod.afternoon = pickNum(todRaw, ["afternoon"]);
      tod.evening = pickNum(todRaw, ["evening"]);
    }

    // Top blocked domains
    var topBlockedRaw = Array.isArray(s.topBlocked)
      ? s.topBlocked
      : (Array.isArray(s.topBlockedDomains) ? s.topBlockedDomains : []);
    var topBlocked = topBlockedRaw
      .map(function (item) {
        return {
          domain: String((item && (item.domain || item.host || item.name)) || ""),
          count: pickNum(item, ["count", "blocks", "blocked", "value"]),
        };
      })
      .filter(function (x) { return x.domain && x.count > 0; })
      .slice(0, 10);

    // Top visited sites
    var topSitesRaw = Array.isArray(s.topSites)
      ? s.topSites
      : (Array.isArray(s.topVisited) ? s.topVisited : (Array.isArray(s.topDomains) ? s.topDomains : []));
    var topSites = topSitesRaw
      .map(function (item) {
        return {
          domain: String((item && (item.domain || item.host || item.name)) || ""),
          visits: pickNum(item, ["visits", "count", "value"]),
          favicon: (item && typeof (item.favicon || item.faviconUrl) === "string") ? (item.favicon || item.faviconUrl) : "",
        };
      })
      .filter(function (x) { return x.domain && x.visits > 0; })
      .slice(0, 10);

    // Search engines
    var engines = [];
    var engRaw = s.searchEngines || s.search_engines;
    if (Array.isArray(engRaw)) {
      engRaw.forEach(function (item) {
        if (!item) return;
        var name = String(item.engine || item.name || item.id || "");
        var cnt = pickNum(item, ["count", "searches", "value"]);
        if (name && cnt > 0) engines.push({ engine: name, count: cnt });
      });
    } else if (engRaw && typeof engRaw === "object") {
      Object.keys(engRaw).forEach(function (k) {
        var cnt = num(engRaw[k]);
        if (cnt > 0) engines.push({ engine: k, count: cnt });
      });
    }
    engines.sort(function (a, b) { return b.count - a.count; });

    // Performance
    var peakTabs = pickNum(s, ["peakTabs", "peakSimultaneousTabs", "peak_tabs"]);
    var tabsOpened = pickNum(s, ["tabsOpened", "tabs_opened"]);
    var liveRustRamBytes = pickNum(s, ["liveRustRamBytes", "rustRamBytes", "live_rust_ram_bytes"]);
    var liveAwakeTabs = pickNum(s, ["liveAwakeTabs", "awakeTabs", "liveTabsAwake", "awake"]);
    var liveSleepingTabs = pickNum(s, ["liveSleepingTabs", "sleepingTabs", "liveTabsSleeping", "sleeping"]);
    var energySecs = pickNum(s, ["energySaverSecs", "energyTimeSecs", "energy_saver_secs"]);
    if (energySecs === 0 && s.energySaverMinutes) energySecs = num(s.energySaverMinutes) * 60;
    if (energySecs === 0 && s.energySaverMs) energySecs = num(s.energySaverMs) / 1000;
    var preloadHits = pickNum(s, ["preloadHits", "preloadWarmups", "preload_hits"]);

    // Downloads
    var downloadsCompleted = pickNum(s, ["downloadsCompleted", "downloadsCount", "downloads_completed"]);
    var downloadsBytes = pickNum(s, ["downloadsBytes", "downloadVolumeBytes", "totalDownloadBytes", "downloads_bytes"]);
    var downloadsAccelerated = pickNum(s, ["downloadsAccelerated", "acceleratedDownloads", "downloads_accelerated"]);
    var avgSpeedBps = pickNum(s, ["avgDownloadSpeedBps", "downloadAvgSpeedBps", "avgSpeedBps", "avg_download_speed_bps"]);
    var peakSpeedBps = pickNum(s, ["peakDownloadSpeedBps", "downloadPeakSpeedBps", "peakSpeedBps", "peak_download_speed_bps"]);

    var catRaw = s.downloadCategories || s.fileCategories || s.categories || {};
    var catCounts = {};
    if (Array.isArray(catRaw)) {
      catRaw.forEach(function (item) {
        if (!item) return;
        var k = String(item.category || item.name || item.key || "").toLowerCase();
        var c = pickNum(item, ["count", "value"]);
        if (k) catCounts[k] = (catCounts[k] || 0) + c;
      });
    } else if (catRaw && typeof catRaw === "object") {
      Object.keys(catRaw).forEach(function (k) {
        catCounts[k.toLowerCase()] = num(catRaw[k]);
      });
    }

    var categories = CATEGORY_SPECS.map(function (spec) {
      var total = 0;
      for (var i = 0; i < spec.aliases.length; i++) {
        var alias = spec.aliases[i].toLowerCase();
        if (catCounts[alias]) total += catCounts[alias];
      }
      return {
        key: spec.key,
        i18n: spec.i18n,
        cls: spec.cls,
        count: total,
      };
    });

    return {
      range: VALID_RANGES[s.range] ? s.range : currentRange,
      adsBlocked: adsBlocked,
      trackersBlocked: trackersBlocked,
      cosmeticHidden: cosmeticHidden,
      totalBlocked: totalBlocked,
      paramsStripped: paramsStripped,
      httpsUpgrades: httpsUpgrades,
      dataSavedBytes: dataSavedBytes,
      timeSavedSecs: timeSavedSecs,
      tabsSlept: tabsSlept,
      memorySavedBytes: memorySavedBytes,
      pageVisits: pageVisits,
      searches: searches,
      avgPerDay: avgPerDay,
      daily: daily,
      timeOfDay: tod,
      topBlocked: topBlocked,
      topSites: topSites,
      searchEngines: engines,
      peakTabs: peakTabs,
      tabsOpened: tabsOpened,
      liveRustRamBytes: liveRustRamBytes,
      liveAwakeTabs: liveAwakeTabs,
      liveSleepingTabs: liveSleepingTabs,
      energySecs: energySecs,
      preloadHits: preloadHits,
      downloadsCompleted: downloadsCompleted,
      downloadsBytes: downloadsBytes,
      downloadsAccelerated: downloadsAccelerated,
      avgSpeedBps: avgSpeedBps,
      peakSpeedBps: peakSpeedBps,
      categories: categories,
    };
  }

  // ------------------------------------------------------------------
  // Renderers
  // ------------------------------------------------------------------

  function renderTopBlocked(items) {
    var list = $("top-blocked-list");
    if (!items.length) {
      renderEmptyState(list);
      return;
    }
    clearNode(list);
    var maxCount = items[0].count || 1;
    items.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "stats-rank-row";

      var name = document.createElement("span");
      name.className = "stats-rank-domain";
      name.textContent = item.domain;
      name.title = item.domain;

      var track = document.createElement("div");
      track.className = "stats-bar-track";
      var fill = document.createElement("div");
      fill.className = "stats-bar-fill accent";
      var pct = Math.max(3, Math.round((item.count / maxCount) * 100));
      fill.style.width = pct + "%";
      track.appendChild(fill);

      var pill = document.createElement("span");
      pill.className = "stats-pill";
      pill.textContent = MB.t("stats.blocksCount", { count: fmtInt(item.count) });

      row.appendChild(name);
      row.appendChild(track);
      row.appendChild(pill);
      list.appendChild(row);
    });
  }

  function createSiteIcon(site) {
    var wrap = document.createElement("span");
    wrap.className = "stats-site-icon";

    function mountMonogram() {
      clearNode(wrap);
      var mono = document.createElement("span");
      mono.className = "stats-site-monogram";
      mono.textContent = MB.monogram(site.domain, "https://" + site.domain);
      mono.style.setProperty("--hue", String(MB.hueFor(site.domain)));
      wrap.appendChild(mono);
    }

    if (site.favicon) {
      var img = document.createElement("img");
      img.className = "stats-site-favicon";
      img.alt = "";
      img.loading = "lazy";
      img.decoding = "async";
      img.src = site.favicon;
      img.addEventListener("error", mountMonogram, { once: true });
      wrap.appendChild(img);
    } else {
      mountMonogram();
    }
    return wrap;
  }

  function renderTopSites(items) {
    var list = $("top-sites-list");
    if (!items.length) {
      renderEmptyState(list);
      return;
    }
    clearNode(list);
    var maxVisits = items[0].visits || 1;
    items.forEach(function (site) {
      var row = document.createElement("div");
      row.className = "stats-rank-row with-icon";

      var identity = document.createElement("div");
      identity.className = "stats-site-id";
      identity.appendChild(createSiteIcon(site));

      var name = document.createElement("span");
      name.className = "stats-rank-domain";
      name.textContent = site.domain;
      name.title = site.domain;
      identity.appendChild(name);

      var track = document.createElement("div");
      track.className = "stats-bar-track";
      var fill = document.createElement("div");
      fill.className = "stats-bar-fill accent";
      var pct = Math.max(3, Math.round((site.visits / maxVisits) * 100));
      fill.style.width = pct + "%";
      track.appendChild(fill);

      var pill = document.createElement("span");
      pill.className = "stats-pill";
      pill.textContent = MB.t("stats.visitsCount", { count: fmtInt(site.visits) });

      row.appendChild(identity);
      row.appendChild(track);
      row.appendChild(pill);
      list.appendChild(row);
    });
  }

  function renderDailyChart(daily) {
    var wrap = $("daily-chart-wrap");
    if (!daily.length) {
      renderEmptyState(wrap);
      return;
    }
    var maxVal = 0;
    daily.forEach(function (d) {
      if (d.visits > maxVal) maxVal = d.visits;
      if (d.blocked > maxVal) maxVal = d.blocked;
    });
    if (maxVal === 0) {
      renderEmptyState(wrap);
      return;
    }

    clearNode(wrap);

    var frame = document.createElement("div");
    frame.className = "stats-daily-frame";

    var topTick = Math.ceil(maxVal);
    var axisMax = topTick <= 1 ? 2 : (topTick % 2 === 0 ? topTick : topTick + 1);
    var midTick = axisMax / 2;

    var yAxis = document.createElement("div");
    yAxis.className = "stats-daily-yaxis";
    var yTop = document.createElement("span");
    yTop.textContent = fmtInt(axisMax);
    var yMid = document.createElement("span");
    yMid.textContent = fmtInt(midTick);
    var yBot = document.createElement("span");
    yBot.textContent = fmtInt(0);
    yAxis.appendChild(yTop);
    yAxis.appendChild(yMid);
    yAxis.appendChild(yBot);

    var plot = document.createElement("div");
    plot.className = "stats-daily-plot";
    if (daily.length > 14) plot.classList.add("dense");

    var grid = document.createElement("div");
    grid.className = "stats-daily-grid";
    grid.setAttribute("aria-hidden", "true");
    grid.appendChild(document.createElement("span"));
    grid.appendChild(document.createElement("span"));
    grid.appendChild(document.createElement("span"));
    plot.appendChild(grid);

    var tooltip = document.createElement("div");
    tooltip.className = "stats-chart-tooltip";
    tooltip.setAttribute("role", "status");
    tooltip.hidden = true;
    plot.appendChild(tooltip);

    var barsRow = document.createElement("div");
    barsRow.className = "stats-daily-bars";
    barsRow.classList.toggle("is-sparse", daily.length > 0 && daily.length <= 4);

    var labelStep = daily.length <= 10 ? 1 : (daily.length <= 20 ? 3 : 5);

    function showTooltip(colEl, d) {
      clearNode(tooltip);
      var dt = document.createElement("div");
      dt.className = "stats-tip-date";
      dt.textContent = fmtShortDate(d.date) || d.date;
      tooltip.appendChild(dt);

      var l1 = document.createElement("div");
      l1.className = "stats-tip-line";
      var dot1 = document.createElement("i");
      dot1.className = "stats-dot accent";
      l1.appendChild(dot1);
      l1.appendChild(document.createTextNode(MB.t("stats.visitsCount", { count: fmtInt(d.visits) })));
      tooltip.appendChild(l1);

      var l2 = document.createElement("div");
      l2.className = "stats-tip-line";
      var dot2 = document.createElement("i");
      dot2.className = "stats-dot secondary";
      l2.appendChild(dot2);
      l2.appendChild(document.createTextNode(MB.t("stats.blocksCount", { count: fmtInt(d.blocked) })));
      tooltip.appendChild(l2);

      var l3 = document.createElement("div");
      l3.className = "stats-tip-line muted";
      l3.textContent = MB.t("stats.totalSearches", { count: fmtInt(d.searches) });
      tooltip.appendChild(l3);

      tooltip.hidden = false;
      var plotRect = plot.getBoundingClientRect();
      var colRect = colEl.getBoundingClientRect();
      var tipW = tooltip.offsetWidth || 140;
      var tipH = tooltip.offsetHeight || 0;
      var maxLeft = Math.max(4, plotRect.width - tipW - 4);
      var center = (colRect.left - plotRect.left) + (colRect.width / 2);
      var left = Math.max(4, Math.min(maxLeft, center - tipW / 2));
      var plotH = Math.max(0, plotRect.height - 20);
      var top = 4;
      if (tipH > 0 && plotH > 0 && top + tipH > plotH - 4) {
        top = Math.max(0, plotH - tipH - 4);
      }
      tooltip.style.transform = "translate3d(" + Math.round(left) + "px, " + Math.round(top - 4) + "px, 0)";
    }

    function hideTooltip() {
      tooltip.hidden = true;
    }

    daily.forEach(function (d, idx) {
      var col = document.createElement("div");
      col.className = "stats-daily-col";
      col.tabIndex = 0;
      col.setAttribute(
        "aria-label",
        (fmtShortDate(d.date) || d.date) + ": " +
          MB.t("stats.visitsCount", { count: fmtInt(d.visits) }) + ", " +
          MB.t("stats.blocksCount", { count: fmtInt(d.blocked) })
      );

      var pair = document.createElement("div");
      pair.className = "stats-daily-pair";

      var vBar = document.createElement("span");
      vBar.className = "stats-daily-bar visits";
      var vPct = d.visits > 0 ? Math.max(3, Math.round((d.visits / axisMax) * 100)) : 0;
      vBar.style.height = vPct + "%";

      var bBar = document.createElement("span");
      bBar.className = "stats-daily-bar blocked";
      var bPct = d.blocked > 0 ? Math.max(3, Math.round((d.blocked / axisMax) * 100)) : 0;
      bBar.style.height = bPct + "%";

      pair.appendChild(vBar);
      pair.appendChild(bBar);

      var lbl = document.createElement("span");
      lbl.className = "stats-daily-xlabel";
      var showLabel = (idx % labelStep === 0) || idx === daily.length - 1;
      lbl.textContent = showLabel ? fmtShortDate(d.date) : "";

      col.appendChild(pair);
      col.appendChild(lbl);

      col.addEventListener("mouseenter", function () { showTooltip(col, d); });
      col.addEventListener("focus", function () { showTooltip(col, d); });
      col.addEventListener("mouseleave", hideTooltip);
      col.addEventListener("blur", hideTooltip);

      barsRow.appendChild(col);
    });

    plot.appendChild(barsRow);
    frame.appendChild(yAxis);
    frame.appendChild(plot);
    wrap.appendChild(frame);
  }

  function renderTimeOfDay(tod) {
    var list = $("tod-list");
    clearNode(list);
    var buckets = [
      { key: "stats.todNight", val: tod.night },
      { key: "stats.todMorning", val: tod.morning },
      { key: "stats.todAfternoon", val: tod.afternoon },
      { key: "stats.todEvening", val: tod.evening },
    ];
    var total = tod.night + tod.morning + tod.afternoon + tod.evening;

    buckets.forEach(function (b) {
      var row = document.createElement("div");
      row.className = "stats-tod-row";

      var head = document.createElement("div");
      head.className = "stats-tod-head";
      var label = document.createElement("span");
      label.className = "stats-tod-label";
      label.textContent = MB.t(b.key);
      var meta = document.createElement("span");
      meta.className = "stats-tod-meta";
      var pct = total > 0 ? Math.round((b.val / total) * 100) : 0;
      meta.textContent = fmtInt(b.val) + " · " + pct + "%";
      head.appendChild(label);
      head.appendChild(meta);

      var track = document.createElement("div");
      track.className = "stats-bar-track";
      var fill = document.createElement("div");
      fill.className = "stats-bar-fill accent";
      fill.style.width = (b.val > 0 ? Math.max(2, pct) : 0) + "%";
      track.appendChild(fill);

      row.appendChild(head);
      row.appendChild(track);
      list.appendChild(row);
    });
  }

  function renderSearchEngines(engines, totalSearches) {
    var badge = $("search-total-badge");
    badge.textContent = MB.t("stats.totalSearches", { count: fmtInt(totalSearches) });

    var list = $("search-engines-list");
    if (!engines.length) {
      renderEmptyState(list);
      return;
    }
    clearNode(list);
    var total = 0;
    engines.forEach(function (e) { total += e.count; });
    if (total <= 0) total = 1;

    engines.forEach(function (item) {
      var row = document.createElement("div");
      row.className = "stats-engine-row";

      var name = document.createElement("span");
      name.className = "stats-engine-name";
      name.textContent = engineDisplayName(item.engine);

      var track = document.createElement("div");
      track.className = "stats-bar-track";
      var fill = document.createElement("div");
      fill.className = "stats-bar-fill accent";
      var pct = Math.max(3, Math.round((item.count / total) * 100));
      fill.style.width = pct + "%";
      track.appendChild(fill);

      var val = document.createElement("span");
      val.className = "stats-pill";
      val.textContent = fmtInt(item.count) + " (" + pct + "%)";

      row.appendChild(name);
      row.appendChild(track);
      row.appendChild(val);
      list.appendChild(row);
    });
  }

  function renderDownloadCategories(categories) {
    var container = $("dl-cat-container");
    var total = 0;
    categories.forEach(function (c) { total += c.count; });
    if (total <= 0) {
      renderEmptyState(container);
      return;
    }

    clearNode(container);

    var segBar = document.createElement("div");
    segBar.className = "stats-cat-bar";
    categories.forEach(function (c) {
      if (c.count <= 0) return;
      var seg = document.createElement("span");
      seg.className = "stats-cat-seg " + c.cls;
      var pct = (c.count / total) * 100;
      seg.style.width = pct.toFixed(2) + "%";
      seg.title = MB.t(c.i18n) + ": " + fmtInt(c.count) + " (" + Math.round(pct) + "%)";
      segBar.appendChild(seg);
    });
    container.appendChild(segBar);

    var legend = document.createElement("div");
    legend.className = "stats-cat-legend";
    categories.forEach(function (c) {
      if (c.count <= 0) return;
      var item = document.createElement("div");
      item.className = "stats-cat-item";

      var left = document.createElement("span");
      left.className = "stats-cat-item-label";
      var dot = document.createElement("i");
      dot.className = "stats-cat-dot " + c.cls;
      left.appendChild(dot);
      left.appendChild(document.createTextNode(MB.t(c.i18n)));

      var right = document.createElement("span");
      right.className = "stats-cat-item-val";
      var pct = Math.round((c.count / total) * 100);
      right.textContent = fmtInt(c.count) + " · " + pct + "%";

      item.appendChild(left);
      item.appendChild(right);
      legend.appendChild(item);
    });
    container.appendChild(legend);
  }

  function renderAll() {
    document.title = MB.t("stats.title");
    $("stats-reset-cancel").textContent = cancelLabel();
    updateResetConfirmButton();

    var d = normalizeStats(lastStats);

    // Sync active range radio
    currentRange = d.range;
    document.querySelectorAll('input[name="stats-range"]').forEach(function (input) {
      input.checked = input.value === currentRange;
    });

    // Human summary sentence
    $("stats-summary").textContent = MB.t("stats.summarySentence", {
      blocked: fmtInt(d.totalBlocked),
      ram: fmtRamBytes(d.memorySavedBytes),
      visits: fmtInt(d.pageVisits),
    });

    // 1. Hero KPIs
    $("kpi-blocked-val").textContent = fmtInt(d.totalBlocked);
    $("kpi-blocked-sub").textContent = MB.t("stats.kpiBlockedSub", {
      data: fmtBytes(d.dataSavedBytes),
      time: fmtSavedTime(d.timeSavedSecs),
    });

    $("kpi-memory-val").textContent = fmtRamBytes(d.memorySavedBytes);
    $("kpi-memory-sub").textContent = MB.t("stats.kpiMemorySub", {
      tabs: fmtInt(d.tabsSlept),
    });

    $("kpi-visits-val").textContent = fmtInt(d.pageVisits + d.searches);
    $("kpi-visits-sub").textContent = MB.t("stats.kpiVisitsSub", {
      avg: fmtAvg(d.avgPerDay),
      searches: fmtInt(d.searches),
    });

    $("kpi-downloads-val").textContent = fmtInt(d.downloadsCompleted);
    $("kpi-downloads-sub").textContent = MB.t("stats.kpiDownloadsSub", {
      size: fmtBytes(d.downloadsBytes),
      accel: fmtInt(d.downloadsAccelerated),
    });

    // 2. Privacy & AdBlock
    $("priv-ads").textContent = fmtInt(d.adsBlocked);
    $("priv-trackers").textContent = fmtInt(d.trackersBlocked);
    $("priv-cosmetic").textContent = fmtInt(d.cosmeticHidden);
    $("priv-params").textContent = fmtInt(d.paramsStripped);
    $("priv-https").textContent = fmtInt(d.httpsUpgrades);
    $("priv-data").textContent = fmtBytes(d.dataSavedBytes);
    renderTopBlocked(d.topBlocked);

    // 3. Browsing & Search
    renderDailyChart(d.daily);
    renderTopSites(d.topSites);
    renderTimeOfDay(d.timeOfDay);
    renderSearchEngines(d.searchEngines, d.searches);

    // 4. Performance & Browser Health
    $("perf-tabs-slept").textContent = fmtInt(d.tabsSlept);
    $("perf-peak-tabs").textContent = fmtInt(d.peakTabs);
    $("perf-tabs-opened").textContent = fmtInt(d.tabsOpened);
    $("perf-rust-ram").textContent = fmtMb(d.liveRustRamBytes);
    $("perf-live-ratio").textContent = MB.t("stats.liveTabsRatio", {
      awake: fmtInt(d.liveAwakeTabs),
      sleeping: fmtInt(d.liveSleepingTabs),
    });
    $("perf-energy-time").textContent = fmtEnergyTime(d.energySecs);
    $("perf-preload-hits").textContent = fmtInt(d.preloadHits);

    // 5. Downloads & Speed
    $("dl-files").textContent = fmtInt(d.downloadsCompleted);
    $("dl-volume").textContent = fmtBytes(d.downloadsBytes);
    $("dl-avg-speed").textContent = fmtSpeed(d.avgSpeedBps);
    $("dl-peak-speed").textContent = fmtSpeed(d.peakSpeedBps);
    $("dl-accelerated").textContent = fmtInt(d.downloadsAccelerated);
    renderDownloadCategories(d.categories);
  }

  // ------------------------------------------------------------------
  // Period Selector
  // ------------------------------------------------------------------

  document.querySelectorAll('input[name="stats-range"]').forEach(function (input) {
    input.addEventListener("change", function () {
      if (!input.checked) return;
      var next = input.value;
      if (!VALID_RANGES[next]) return;
      currentRange = next;
      MB.send({ cmd: "getStats", range: currentRange });
    });
  });

  // ------------------------------------------------------------------
  // Double-Confirmation Reset Modal
  // ------------------------------------------------------------------

  var resetModal = $("stats-reset-modal");
  var resetDialog = $("stats-reset-dialog");
  var resetCancel = $("stats-reset-cancel");
  var resetConfirm = $("stats-reset-confirm");

  function triggerEnterAnim(el, cls) {
    if (!el) return;
    el.classList.remove(cls);
    void el.offsetWidth;
    el.classList.add(cls);
  }

  function updateResetConfirmButton() {
    resetConfirm.textContent = MB.t(resetArmed ? "stats.resetConfirmSecond" : "stats.resetConfirmAction");
    resetConfirm.classList.toggle("confirm", resetArmed);
  }

  function openResetModal() {
    lastFocused = document.activeElement;
    resetArmed = false;
    updateResetConfirmButton();
    resetModal.hidden = false;
    triggerEnterAnim(resetModal, "mb-fade-enter");
    triggerEnterAnim(resetDialog, "mb-modal-enter");
    setTimeout(function () { resetCancel.focus(); }, 0);
  }

  function closeResetModal() {
    resetModal.hidden = true;
    resetArmed = false;
    updateResetConfirmButton();
    if (lastFocused && typeof lastFocused.focus === "function" && document.contains(lastFocused)) {
      lastFocused.focus();
    }
    lastFocused = null;
  }

  $("stats-reset-btn").addEventListener("click", openResetModal);
  resetCancel.addEventListener("click", closeResetModal);
  resetModal.addEventListener("click", function (e) {
    if (e.target === resetModal) closeResetModal();
  });

  resetConfirm.addEventListener("click", function () {
    if (!resetArmed) {
      resetArmed = true;
      updateResetConfirmButton();
      return;
    }
    closeResetModal();
    MB.send({ cmd: "resetStats", confirm: true });
  });

  document.addEventListener("keydown", function (e) {
    if (e.key === "Escape" && !resetModal.hidden) {
      e.preventDefault();
      e.stopPropagation();
      closeResetModal();
    }
  });

  // ------------------------------------------------------------------
  // IPC Message Bridge (window.mbPage & window.mbReceive)
  // ------------------------------------------------------------------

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
    if (msg.type === "statsData") {
      if (msg.appearance) MB.applyAppearance(msg.appearance);
      lastStats = msg.stats || msg;
      renderAll();
      return;
    }
    if (msg.type === "statsReset") {
      MB.send({ cmd: "getStats", range: currentRange });
      return;
    }
    if (msg.type === "state") {
      if (msg.appearance) MB.applyAppearance(msg.appearance);
      if (msg.stats && typeof msg.stats === "object") {
        lastStats = msg.stats;
        renderAll();
      }
    }
  }

  handleMessage.receive = handleMessage;
  window.mbPage = handleMessage;
  window.mbReceive = handleMessage;
  window.mbOnLocaleChange = renderAll;

  document.addEventListener("visibilitychange", function () {
    if (!document.hidden) {
      MB.send({ cmd: "getStats", range: currentRange });
    }
  });

  MB.applyI18n();
  renderAll();
  MB.send({ cmd: "ready" });
})();
