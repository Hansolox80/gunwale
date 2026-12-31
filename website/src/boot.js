/*
  Runs inline in <head>, before the first paint (see vite.config.ts). It writes
  on <html> the theme and the visitor's system, so the page never flashes
  another theme or the wrong download button, and it takes a first visit to the
  address of the visitor's language.
*/
(function () {
  var root = document.documentElement;
  var zones = __ZONES__;
  var prefixes = __PREFIXES__;
  var locales = Object.keys(zones);

  function saved(key) {
    try { return localStorage.getItem(key); } catch (error) { return null; }
  }

  /*
    React is on its way: the parts that need it are visible, and the lists that
    it folds are folded. Without scripts, or if they fail to load, everything is
    unfolded and the rest of the page works by itself (styles.css, data-live).
  */
  root.dataset.live = "";
  addEventListener("error", function (event) {
    if (event.target.localName === "script") delete root.dataset.live;
  }, true);

  var theme = saved("theme");
  if (theme !== "dark" && theme !== "light") {
    theme = matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  }
  root.dataset.theme = theme;
  document.querySelector('meta[name="theme-color"]').content = __COLORS__[theme];

  function known(tag) {
    var base = String(tag).toLowerCase().split("-")[0];
    return locales.find(function (id) { return id.toLowerCase().split("-")[0] === base; });
  }

  // Where the visitor is, from the time zone of the computer: nothing is asked over the network.
  function ofRegion() {
    var zone;
    try { zone = Intl.DateTimeFormat().resolvedOptions().timeZone; } catch (error) { return; }
    return locales.find(function (id) { return zones[id].indexOf(zone) >= 0; });
  }

  /*
    A browser in one of the other languages of the site decides alone. Many come
    in English without anyone asking, so there the region decides. When the
    browser and the region don't agree, it is the first language: English.
  */
  function guess() {
    var spoken = (navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language]).map(known);
    if (spoken[0] && spoken[0] !== locales[0]) return spoken[0];
    var local = ofRegion();
    return local && (spoken[0] || spoken.indexOf(local) > 0) ? local : locales[0];
  }

  /*
    An address with a language always opens in that language. The addresses
    without one are in English: there the visitor's choice or the guess decides,
    except when a link of this site led here, which is a choice too.
  */
  var ofAddress = locales.find(function (id) {
    return prefixes[id] && (location.pathname.toLowerCase() + "/").indexOf(prefixes[id] + "/") === 0;
  });
  var choice = saved("language");
  var language = ofAddress || (locales.indexOf(choice) < 0 ? guess() : choice);
  var inside = document.referrer.indexOf(location.origin + "/") === 0;
  root.dataset.language = language;
  if (prefixes[language] && !ofAddress && !inside && root.dataset.page !== "notFound") {
    /*
      Not at once: browsers stop reading a page that is leaving, and on a slow
      network the window would stay empty. Read to its end, this page shows its
      background and, after a moment, its text (styles.css, data-moving).
    */
    root.dataset.moving = "";
    document.addEventListener("readystatechange", function () {
      location.replace(prefixes[language] + location.pathname + location.search + location.hash);
    }, { once: true });
  }

  // A page opens at the #section of its address at once. Links on the page scroll to it.
  addEventListener("click", function () { root.dataset.smooth = ""; }, { capture: true, once: true });

  var agent = navigator.userAgent;
  var hints = navigator.userAgentData;
  var system = (hints && hints.platform) || agent;
  var handheld = /android|iphone|ipad|ipod|mobile/i.test(agent) || (/mac/i.test(agent) && navigator.maxTouchPoints > 1);
  var os = handheld || /cros|chrome os/i.test(agent) ? "other"
    : /win/i.test(system) ? "windows"
    : /mac/i.test(system) ? "macos"
    : /linux|x11/i.test(system) ? "linux"
    : "other";
  root.dataset.os = os;

  /*
    The processor. Browsers made from Chromium tell it when asked, and Firefox
    writes it in its name on Linux. On a Mac, Safari and Firefox always say
    Intel: there it stays "unknown" and the page offers the files for both.
  */
  if (hints && hints.getHighEntropyValues) {
    hints.getHighEntropyValues(["architecture"]).then(function (values) {
      if (!values.architecture) return;
      root.dataset.arch = values.architecture === "arm" ? "arm" : "x64";
      dispatchEvent(new Event("arch"));
    }, function () {});
  } else if (os === "linux") {
    root.dataset.arch = /aarch64|armv/i.test(agent) ? "arm" : "x64";
  }
})();
