// Statistics report. Everything comes from the local database; charts are
// plain elements, drawn once per answer, with no idle work.
(function () {
  "use strict";

  var MB = window.MB;
  var L = window.MBList;
  var el = L.el;
  var $ = function (id) { return document.getElementById(id); };

  var MB_SIZE = 1024 * 1024;
  var DAY_MS = 86400000;
  var MAX_BARS = 31;

  var range = "7d";
  var stats = null;
  var memory = null;
  var isPrivate = false;
  var bars = []; // points on screen: { from, to, visits, blocked, searches }
  var tip = null;

  var ENGINES = {
    duckduckgo: "DuckDuckGo",
    brave: "Brave Search",
  };

  var FILE_TYPES = {
    installers: "stats.catInstallers",
    documents: "stats.catDocs",
    docs: "stats.catDocs",
    images: "stats.catImages",
    archives: "stats.catArchives",
    media: "stats.catMedia",
    other: "stats.catOther",
  };

  // ---------- Formatting ----------

  function locale() {
    return MB.meta.language || "en";
  }

  function num(v) {
    var n = Number(v);
    return isFinite(n) && n > 0 ? n : 0;
  }

  function fmt(n, digits) {
    return num(n).toLocaleString(locale(), {
      minimumFractionDigits: digits || 0,
      maximumFractionDigits: digits || 0,
    });
  }

  function fmtMb(b) {
    return fmt(b / MB_SIZE, b < 100 * MB_SIZE ? 1 : 0);
  }

  function fmtBytes(value) {
    var b = num(value);
    if (b < 1024) return MB.t("downloads.bytes", { n: fmt(b) });
    if (b < MB_SIZE) return MB.t("downloads.kb", { n: fmt(b / 1024) });
    if (b < 1024 * MB_SIZE) return MB.t("downloads.mb", { n: fmtMb(b) });
    return MB.t("downloads.gb", { n: fmt(b / (1024 * MB_SIZE), 1) });
  }

  function fmtSpeed(value) {
    var b = num(value);
    if (!b) return "–";
    if (b < 1024) return MB.t("downloads.speedBps", { n: fmt(b) });
    if (b < MB_SIZE) return MB.t("downloads.speedKbps", { n: fmt(b / 1024) });
    return MB.t("downloads.speedMbps", { n: fmtMb(b) });
  }

  function fmtUnit(n, unit) {
    return n.toLocaleString(locale(), { style: "unit", unit: unit, unitDisplay: "short" });
  }

  function fmtDuration(seconds) {
    var s = Math.round(num(seconds));
    if (s < 60) return fmtUnit(s, "second");
    var m = Math.floor(s / 60);
    if (m < 60) return fmtUnit(m, "minute");
    return fmtUnit(Math.floor(m / 60), "hour") + (m % 60 ? " " + fmtUnit(m % 60, "minute") : "");
  }

  function fmtShare(part, total) {
    return MB.percent(total > 0 ? (part / total) * 100 : 0);
  }

  // Day keys are calendar days ("2026-12-22"); UTC keeps the maths exact.
  function parseDay(key) {
    var m = /^(\d{4})-(\d{2})-(\d{2})/.exec(key || "");
    return m ? Date.UTC(+m[1], m[2] - 1, +m[3]) : NaN;
  }

  function fmtDay(time, withYear) {
    var opts = { day: "numeric", month: "short", timeZone: "UTC" };
    if (withYear) opts.year = "2-digit";
    return new Date(time).toLocaleDateString(locale(), opts).replace(/ de /g, " ").replace(/\.$/, "");
  }

  // ---------- Daily activity ----------

  // The database only stores days with activity. Fill the gaps, then group
  // long ranges so that bars stay readable.
  function buildBars(daily) {
    var byDay = {};
    var first = Infinity;
    // Rust counts by the local calendar day, so "today" is the local one too.
    var now = new Date();
    var last = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate());
    daily.forEach(function (d) {
      var time = parseDay(d.day);
      if (isNaN(time)) return;
      byDay[time] = d;
      first = Math.min(first, time);
      last = Math.max(last, time);
    });
    if (first === Infinity) return [];
    if (range === "7d") first = last - 6 * DAY_MS;
    if (range === "30d") first = last - 29 * DAY_MS;

    var days = Math.round((last - first) / DAY_MS) + 1;
    var step = days <= MAX_BARS ? 1 : Math.ceil(days / MAX_BARS / 7) * 7;
    var out = [];
    for (var time = last - (Math.ceil(days / step) * step - 1) * DAY_MS; time <= last; time += step * DAY_MS) {
      var point = { from: time, to: time + (step - 1) * DAY_MS, visits: 0, blocked: 0, searches: 0 };
      for (var t = point.from; t <= point.to; t += DAY_MS) {
        if (!byDay[t]) continue;
        point.visits += num(byDay[t].visits);
        point.blocked += num(byDay[t].blocked);
        point.searches += num(byDay[t].searches);
      }
      out.push(point);
    }
    return out;
  }

  // Smallest round axis top that also splits into two whole halves.
  function axisTop(max) {
    var base = Math.pow(10, Math.floor(Math.log10(Math.max(max, 1))));
    var nice = [1, 2, 3, 4, 5, 6, 8, 10].find(function (m) { return m * base >= max && (m * base) % 2 === 0; });
    return nice ? nice * base : Math.max(2, 10 * base);
  }

  function barLabel(p) {
    var wide = p.to - p.from > 0;
    return wide ? fmtDay(p.from) + " – " + fmtDay(p.to, true) : fmtDay(p.from);
  }

  function renderPlot(figure, key) {
    var old = figure.querySelector(".daily-plot");
    if (old) old.remove();
    var top = axisTop(bars.reduce(function (m, p) { return Math.max(m, p[key]); }, 0));

    var plot = el("div", "daily-plot");
    plot.setAttribute("aria-hidden", "true");
    [top, top / 2, 0].forEach(function (value) {
      plot.appendChild(el("span", "daily-tick", fmt(value)));
    });
    // About six date labels fit next to each other.
    var every = Math.ceil(bars.length / 7);
    var columns = el("div", "daily-bars");
    bars.forEach(function (p, i) {
      var col = el("div", "daily-col");
      if (p[key] > 0) {
        var bar = el("span", "daily-bar");
        bar.style.height = Math.max(1, (p[key] / top) * 100) + "%";
        col.appendChild(bar);
      }
      if ((bars.length - 1 - i) % every === 0) col.appendChild(el("span", "daily-date", fmtDay(p.from)));
      columns.appendChild(col);
    });
    plot.appendChild(columns);
    figure.appendChild(plot);
  }

  function renderDaily(daily) {
    hideTip();
    bars = buildBars(daily);
    var chart = $("daily-chart");
    // A single day is already in the figures above.
    chart.parentNode.hidden = bars.length < 2;
    if (bars.length < 2) return;
    chart.setAttribute("aria-label", MB.t("stats.dailyActivity"));
    renderPlot($("daily-visits"), "visits");
    renderPlot($("daily-blocked"), "blocked");
  }

  // One tooltip for both plots: the same day is marked in each of them.
  function showTip(index, figure) {
    var p = bars[index];
    if (!p) return;
    hideTip();
    tip = el("div", "daily-tip");
    tip.setAttribute("role", "status");
    tip.appendChild(el("strong", null, barLabel(p)));
    [["pagesVisited", p.visits], ["searchesLabel", p.searches], ["kpiBlocked", p.blocked]].forEach(function (line) {
      var item = el("div");
      item.appendChild(el("span", null, MB.t("stats." + line[0])));
      item.appendChild(el("span", null, fmt(line[1])));
      tip.appendChild(item);
    });
    tip.dataset.index = index;
    document.querySelectorAll(".daily-bars").forEach(function (box) {
      box.children[index].classList.add("active");
    });
    figure.appendChild(tip);
    var col = figure.querySelectorAll(".daily-col")[index];
    var center = col.getBoundingClientRect().left - figure.getBoundingClientRect().left + col.offsetWidth / 2;
    var left = Math.max(0, Math.min(figure.offsetWidth - tip.offsetWidth, center - tip.offsetWidth / 2));
    tip.style.transform = "translateX(" + Math.round(left) + "px)";
  }

  function hideTip() {
    if (!tip) return;
    tip.remove();
    tip = null;
    document.querySelectorAll(".daily-col.active").forEach(function (c) { c.classList.remove("active"); });
  }

  $("daily-chart").addEventListener("pointermove", function (e) {
    var figure = e.target.closest(".daily");
    var box = figure && figure.querySelector(".daily-bars");
    if (!box) return hideTip();
    var rect = box.getBoundingClientRect();
    var index = Math.floor(((e.clientX - rect.left) / rect.width) * bars.length);
    if (index < 0 || index >= bars.length) return hideTip();
    if (!tip || Number(tip.dataset.index) !== index || tip.parentNode !== figure) showTip(index, figure);
  });
  $("daily-chart").addEventListener("pointerleave", hideTip);
  $("daily-chart").addEventListener("blur", hideTip);
  $("daily-chart").addEventListener("keydown", function (e) {
    if (e.key === "Escape") return hideTip();
    var move = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
    if (!move) return;
    e.preventDefault();
    var from = tip ? Number(tip.dataset.index) : (move < 0 ? bars.length : -1);
    showTip(Math.max(0, Math.min(bars.length - 1, from + move)), $("daily-visits"));
  });

  // ---------- Ranked lists ----------

  // rows: { label, count, site?, favicon? }. Bars are relative to the largest
  // row; `total` adds each row's share.
  function renderRank(list, rows, total) {
    list.textContent = "";
    if (!rows.length) {
      list.appendChild(el("li", "rank-none", MB.t("stats.emptyList")));
      return;
    }
    var max = rows.reduce(function (m, r) { return Math.max(m, r.count); }, 1);
    rows.forEach(function (r) {
      var item = el("li");
      var name = el("span", "rank-name");
      if (r.site) name.appendChild(L.siteIcon("https://" + r.label, r.label, r.favicon));
      var label = el("span", r.site ? "rank-site" : null, r.label);
      if (r.site) label.title = r.label;
      name.appendChild(label);
      item.appendChild(name);
      var bar = el("span", "rank-bar");
      if (r.count > 0) {
        bar.appendChild(el("span"));
        bar.firstChild.style.width = Math.max(1, (r.count / max) * 100) + "%";
      }
      item.appendChild(bar);
      item.appendChild(el("span", "rank-count", fmt(r.count)));
      if (total != null) item.appendChild(el("span", "rank-share", fmtShare(r.count, total)));
      list.appendChild(item);
    });
  }

  function sum(rows) {
    return rows.reduce(function (n, r) { return n + r.count; }, 0);
  }

  function domains(items) {
    return (items || []).slice(0, 10).map(function (d) {
      return { label: d.domain, count: num(d.count), site: true, favicon: d.favicon };
    });
  }

  function engineRows(items) {
    return (items || []).map(function (e) {
      var name = String(e.name || "");
      var label = name === "custom"
        ? MB.t("stats.engineCustom")
        : ENGINES[name.toLowerCase()] || name.charAt(0).toUpperCase() + name.slice(1);
      return { label: label, count: num(e.count) };
    });
  }

  function fileTypeRows(items) {
    return (items || []).map(function (c) {
      return { label: MB.t(FILE_TYPES[String(c.name).toLowerCase()] || "stats.catOther"), count: num(c.count) };
    });
  }

  // ---------- Report ----------

  function hasActivity(s) {
    return (s.daily || []).length > 0 && [
      "pageVisits", "searches", "totalBlocked", "cosmeticHidden", "paramsStripped", "httpsUpgrades",
      "tabsOpened", "tabsSlept", "energySaverSecs", "downloadsCompleted",
    ].some(function (key) { return num(s[key]) > 0; });
  }

  function set(id, value) {
    $(id).textContent = value;
  }

  function render() {
    if (!stats && !isPrivate) return;
    var s = stats || {};
    document.querySelectorAll('input[name="stats-range"]').forEach(function (input) {
      input.checked = input.value === range;
    });

    var any = !isPrivate && hasActivity(s);
    $("stats-report").hidden = !any;
    $("stats-none").hidden = any;
    if (!any) return;

    var actions = num(s.pageVisits) + num(s.searches);
    set("kpi-blocked-val", fmt(s.totalBlocked));
    set("kpi-blocked-sub", MB.t("stats.kpiBlockedSub", { data: fmtBytes(s.estimatedDataSavedBytes) }));
    set("kpi-memory-val", fmtBytes(s.memorySavedBytes));
    set("kpi-memory-sub", MB.t("stats.kpiMemorySub", { tabs: fmt(s.tabsSlept) }));
    set("kpi-visits-val", fmt(actions));
    var average = actions / Math.max(1, num(s.daysInRange));
    set("kpi-visits-sub", MB.t("stats.kpiVisitsSub", { avg: fmt(average, average < 10 ? 1 : 0) }));
    set("kpi-downloads-val", fmt(s.downloadsCompleted));
    set("kpi-downloads-sub", MB.t("stats.kpiDownloadsSub", { size: fmtBytes(s.downloadsBytes) }));

    renderDaily(s.daily);

    renderRank($("top-sites-list"), domains(s.topVisitedDomains));
    var tod = (s.timeOfDay || []).map(num);
    var parts = ["todNight", "todMorning", "todAfternoon", "todEvening"].map(function (key, i) {
      return { label: MB.t("stats." + key), count: tod[i] || 0 };
    });
    renderRank($("tod-list"), parts, sum(parts));
    var engines = engineRows(s.searchEngines);
    set("search-title", MB.t("stats.searchBreakdown", { count: fmt(s.searches) }));
    renderRank($("search-engines-list"), engines, sum(engines));

    set("priv-ads", fmt(s.adsBlocked));
    set("priv-trackers", fmt(s.trackersBlocked));
    set("priv-cosmetic", fmt(s.cosmeticHidden));
    set("priv-params", fmt(s.paramsStripped));
    set("priv-https", fmt(s.httpsUpgrades));
    set("priv-data", fmtBytes(s.estimatedDataSavedBytes));
    set("priv-time", fmtDuration(num(s.estimatedTimeSavedMs) / 1000));
    renderRank($("top-blocked-list"), domains(s.topBlockedDomains));

    set("perf-tabs-opened", fmt(s.tabsOpened));
    set("perf-tabs-slept", fmt(s.tabsSlept));
    set("perf-peak-tabs", fmt(s.peakTabs));
    set("perf-energy-time", fmtDuration(s.energySaverSecs));
    set("perf-live-ratio", MB.t("stats.liveTabsRatio", {
      awake: fmt(s.liveAwakeTabs),
      sleeping: fmt(s.liveSleepingTabs),
    }));

    set("dl-files", fmt(s.downloadsCompleted));
    set("dl-volume", fmtBytes(s.downloadsBytes));
    set("dl-avg-speed", fmtSpeed(s.avgDownloadSpeedBps));
    set("dl-peak-speed", fmtSpeed(s.peakDownloadSpeedBps));
    set("dl-accelerated", fmt(s.downloadsAccelerated));
    var types = fileTypeRows(s.downloadCategories);
    $("dl-types").hidden = !types.length;
    renderRank($("dl-cat-list"), types, sum(types));
  }

  function request() {
    MB.send({ cmd: "getStats", range: range });
  }

  // ---------- Memory now: read when the page shows or on the button, never by itself ----------

  var measuring = false, reading = MB.steady(), SETTLED = 3000;

  function measure(after) {
    if (measuring) return;
    measuring = true;
    // While a page opens the engine has a process more than usual, and what it needs only then.
    setTimeout(function () { MB.send({ cmd: "getMemory" }); }, after);
    reading.wait(function () { set("memory-total", MB.t("stats.memoryWait")); });
  }

  function renderMemory() {
    var os = MB.meta.platform;
    set("memory-engine", MB.t("stats.memoryEngine" + (os === "windows" ? "Windows" : "Other")));
    set("memory-method", MB.t("stats.memoryMethod" + ({ windows: "Windows", macos: "Mac" }[os] || "Linux")));
    if (!memory) return;
    var size = function (mb) { return fmtBytes(mb * MB_SIZE); };
    set("memory-total", memory.processes
      ? MB.t("stats.memoryTotal", { ram: size(memory.ram), count: fmt(memory.processes) })
      : MB.t("stats.memoryUnknown"));
    // What the system has moved out of memory is worth a sentence once it is a tenth.
    $("memory-reserved").hidden = !(num(memory.reserved) > memory.ram * 1.1);
    set("memory-reserved", MB.t("stats.memoryReserved", { size: size(num(memory.reserved)) }));
    $("memory-parts").replaceChildren.apply($("memory-parts"), memory.parts.map(function (part) {
      var row = document.createElement("div");
      var kind = MB.t("stats.memory" + part.kind.charAt(0).toUpperCase() + part.kind.slice(1));
      row.appendChild(document.createElement("dt")).textContent = part.count > 1
        ? MB.t("stats.memoryKindCount", { kind: kind, count: fmt(part.count) })
        : kind;
      row.appendChild(document.createElement("dd")).textContent = size(part.ram);
      return row;
    }));
  }

  $("memory-again").addEventListener("click", function () { measure(0); });

  $("stats-range-group").addEventListener("change", function (e) {
    range = e.target.value;
    request();
  });

  $("stats-reset-btn").addEventListener("click", function () {
    MB.confirm({
      title: MB.t("stats.resetConfirmTitle"),
      desc: MB.t("stats.resetConfirmBody"),
      ack: MB.t("modal.clearAcknowledge"),
      confirmLabel: MB.t("stats.resetConfirmAction"),
      onConfirm: function () { MB.send({ cmd: "resetStats", confirm: true }); },
    });
  });

  // ---------- Messages ----------

  L.initPage("stats", function () { render(); renderMemory(); }, function (msg) {
    if (msg.type === "state") {
      isPrivate = !!msg.isPrivate;
      $("stats-none").dataset.i18n = isPrivate ? "stats.private" : "stats.emptyPeriod";
      $("stats-none").textContent = MB.t($("stats-none").dataset.i18n);
      $("stats-range-group").hidden = $("stats-reset-btn").hidden = isPrivate;
      render();
      renderMemory();
    } else if (msg.type === "statsData") {
      stats = msg.stats || {};
      range = stats.range || range;
      render();
    } else if (msg.type === "memoryNow") {
      memory = msg.now;
      measuring = false;
      reading.done(renderMemory);
    } else if (msg.type === "statsReset") {
      request();
    }
  });

  document.addEventListener("visibilitychange", function () {
    if (document.hidden) return;
    request();
    measure(SETTLED);
  });

  MB.send({ cmd: "ready" });
  measure(SETTLED);
})();
