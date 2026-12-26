// What the New Tab page and its miniature in Settings share: the patterns, the presets, and the
// picture that a person picks.
(function () {
  "use strict";

  // One tile each: its width, its height and the lines on it. The third are the depth lines of a chart.
  var PATTERNS = {
    dots: [24, 24, '<circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none"/>'],
    grid: [32, 32, '<path d="M32 .5H.5V32"/>'],
    contours: [320, 320, '<path d="M0 130q5 6 6 10 2 4 2 8 1 4 0 8-1 4-2 8-2 4-6 8M320 130q-8-5-12-6-4 0-8 0-4 0-8 1-4 1-16 5-12 4-16 5-4 0-8-1-4-2-12-7-8-6-12-8-4-2-8-3-4-1-8-1-4 0-8 1-4 1-8 2-4 2-8 6-4 4-5 8-1 4-1 8-1 4 1 12 1 9 7 24 6 16 6 20 1 4 0 8 0 4-2 9-2 5-4 12-2 7-2 11-1 4 0 8 0 4 2 8 2 5 6 7 4 2 8 2 4 0 8-2 4-2 6-7 2-4 3-8 1-4 1-8 0-4-1-16-2-12-1-16 1-4 3-8 2-4 6-8 4-4 7-7 4-2 8-4 4-1 8-1 4 1 16 4 12 3 16 3 4 0 8 0 4 0 8-1 4-1 8-3 4-1 12-7M0 110q8 6 12 12 4 6 5 10 2 4 3 12 1 8 0 12 0 4-1 8-1 4-2 6-1 2-2 4-2 2-4 5-3 2-11 8M320 110q-8-2-12-3-4 0-20 1-16 2-20 2-4-1-8-2-4 0-12-3-8-3-16-4-8-2-12-2-4 0-12 1-8 1-16 3-8 3-13 6-6 3-9 7-2 4-3 8-1 4-1 8-1 4 0 12 1 8 3 20 2 12 3 20 1 8 1 16-1 8-3 24-2 16-2 20 0 4 1 8 0 4 2 8 1 4 4 8 3 4 6 6 3 3 7 4 4 2 8 3 4 1 12 1 8 0 12-1 4-1 8-3 4-3 7-9 3-5 4-9 1-4 3-16 2-12 3-16 1-4 2-8 2-4 6-8 3-4 7-7 4-2 8-3 4-2 20-5 16-4 32-10M0 92q8 3 12 7 4 3 7 8 3 5 6 13 3 8 4 20 2 12 1 20 0 8-1 12-2 4-3 7-2 3-3 4-1 1-6 5-5 4-17 10M320 92q-16-3-28-4-12 0-24-2-12-2-20-2-8 0-48 5-40 5-44 6-4 1-6 5-2 4-1 12 0 8 4 32 3 24 4 32 1 8 1 16-1 8-2 24-2 16-2 24 0 8 0 12 1 4 2 8 0 4 2 9 2 4 4 8 2 3 4 5 2 2 5 4 2 2 8 4 5 2 21 5 16 2 24 3 8 1 12 0 4-1 5-1 1-1 4-5 4-4 5-8 1-4 2-16 2-12 3-20 2-8 3-12 2-4 4-8 3-4 6-8 4-3 8-6 4-2 9-4 4-2 35-12M116 54q-4 1-5 1 0 1-1 5 0 4 1 7 1 2 2 4 1 1 4 3 3 2 7 3 4 1 6-2 1-3 1-7-1-4-2-6-1-2-3-4-2-2-4-3-2-2-6-1zM235 0q8 8 11 12 2 4 4 8 1 4 2 8 1 4 1 8 0 4 0 8-1 4-3 8-3 4-7 8-4 4-12 8-8 4-15 6-8 3-16 4-8 1-16 1-8-1-12-2-4-1-8-4-4-3-7-6-2-3-11-19-9-16-9-17-1-1-5-4-4-2-8-3-4 0-8 1-4 1-10 4-7 3-12 8-6 4-9 8-2 3-4 7-1 4-1 8 0 4 1 8 2 4 5 8 3 4 18 16 15 12 18 16 4 4 7 8 3 4 6 12 3 8 5 20 3 12 3 20 1 8 0 16-1 8-4 24-3 16-3 24 1 8 2 16 1 8 4 16 2 8 3 12 1 4 4 10 3 6 7 10 4 4 8 5 4 2 24 5 20 3 28 5 8 3 19 9M276 0q13 24 18 36 5 12 9 16 3 4 17 12M0 64q16 9 20 13 4 3 7 7 2 4 4 7 1 3 2 8 2 5 3 13 2 8 4 32 2 24 2 28 0 4-1 8-1 4-3 8-2 4-4 6-2 1-6 4-5 2-28 9M320 207q-16 6-24 9-8 4-11 6-3 2-7 6-4 4-6 8-2 4-3 8-2 4-3 8 0 4-1 8 0 4 0 12 0 8 1 16 2 8 3 12 1 4 7 20M120 0q-56 33-60 35-4 2-8 3-4 2-8 2-4 0-8 0-4-1-8-2-4-1-12-5-8-4-16-10M174 0q-6 2-10 5-4 2-6 7-2 4-2 8 0 4 1 12 2 8 3 12 2 4 5 9 3 4 7 8 5 3 8 4 4 1 8 2 4 0 8 0 4-1 8-2 4-1 8-3 4-1 7-4 3-2 7-6 3-4 4-8 2-4 2-8 0-4 0-8-1-4-3-8-2-4-6-8-3-4-5-5-2-2-6-4-4-2-9-3M298 0q14 15 22 23M0 217q16-3 20-3 4 0 9 1 5 1 8 2 3 2 6 4 3 3 12 14 9 11 13 14 4 2 8 4 4 1 8 1 4 0 12 0 8 0 12 1 4 1 8 4 4 3 7 8 2 5 4 9 1 3 3 12 1 8 1 12 0 4-2 8-1 4-9 12M320 217q-19 7-25 11-6 4-9 8-4 4-5 8-2 4-3 8-1 4-2 12 0 8 2 16 1 8 5 16 4 8 15 24M174 320q10-1 14-2 4 0 15 2M68 94q-4 0-8 3-4 3-6 9-2 6-3 10 0 4 0 16 0 12 2 20 1 8 2 12 1 4 3 8 2 4 4 6 2 3 6 6 4 2 8 4 4 1 12 3 8 2 12 2 4 0 8 0 4-1 8-3 4-3 5-4 1-2 3-6 2-4 3-8 1-4 1-12 0-8-3-16-2-8-4-12-2-4-5-8-3-4-7-8-4-4-9-7-4-4-12-8-8-4-12-6-4-1-8-1zM3 0q13 6 21 7 8 2 12 2 4 0 12-1 8-1 29-8M0 227q8-1 12-1 4 0 8 1 4 1 7 3 3 2 7 6 4 4 13 17 9 12 13 16 4 4 8 6 4 3 12 5 8 2 12 4 4 2 5 3 2 1 3 5 1 4 0 8-2 4-6 8-4 4-17 12M320 227q-13 5-19 9-5 4-8 8-2 4-4 8-1 4-2 8 0 4 0 8 0 4 1 8 1 4 4 12 4 7 8 12 4 6 8 9 4 4 12 10M3 320l-3-1M188 15q-4 1-8 5-4 4-5 8-1 4 0 8 1 4 4 8 3 4 4 5 1 1 5 2 4 1 8 1 4-1 7-2 4-2 7-6 3-4 4-8 0-4-1-8-1-4-3-6-2-2-6-5-4-2-8-3-4 0-8 1zM84 120q-4-1-8 1-4 1-6 4-2 3-3 7-1 4-1 8 1 4 2 8 1 4 2 7 2 3 6 6 4 4 8 5 4 2 8 1 4 0 8-2 4-3 5-4 1-1 2-5 1-4 0-8 0-4-2-8-1-4-5-9-4-4-8-7-4-2-8-4zM0 239q8 0 11 0 3 1 8 4 5 3 9 8 4 5 6 9 1 4 4 12 2 8 2 12 0 4-2 8-2 4-4 6-2 2-6 3-4 2-8 3-4 0-8-1-4 0-12-4M320 239q-8 4-11 6-4 3-6 7-2 4-3 8-1 4-1 8 1 4 3 10 2 5 6 10 4 5 12 11"/>'],
    waves: [64, 44, '<path d="M0 11q8-7 16 0t16 0 16 0 16 0M-8 33q8-7 16 0t16 0 16 0 16 0 16 0"/>'],
  };
  var drawn = 0;

  // Drawn by the page: nothing to load. `scale`: what one of its pixels measures here.
  function pattern(name, scale) {
    var tile = PATTERNS[name] || PATTERNS.dots;
    var id = "pattern-" + ++drawn;
    return '<svg class="pattern" data-pattern="' + name + '" aria-hidden="true"><pattern id="' + id + '" width="' + tile[0] +
      '" height="' + tile[1] + '" patternUnits="userSpaceOnUse"' + (scale ? ' patternTransform="scale(' + scale + ')"' : "") +
      '><g fill="none" stroke="currentColor">' + tile[2] + '</g></pattern><rect width="100%" height="100%" fill="url(#' + id + ')"/></svg>';
  }

  // What the page shows. The background and the looks of the links stay as they are.
  var PRESETS = {
    zen: { page: "own", showBrand: false, showClock: false, showGreeting: false, showSearch: true, showLinks: false, showSummary: false, showNotes: false },
    classic: { page: "own", showBrand: true, showClock: false, showGreeting: false, showSearch: true, showLinks: true, showSummary: false, showNotes: false },
    dashboard: { page: "own", showClock: true, showDate: true, showGreeting: true, showSearch: true, showLinks: true, showSummary: true, showNotes: true },
    blank: { page: "blank" },
  };

  function follows(prefs, preset) {
    return Object.keys(PRESETS[preset]).every(function (key) { return prefs[key] === PRESETS[preset][key]; });
  }

  // Large enough to cover a screen, and never more than 2.5 million pixels (`kept_size` in wallpaper.rs).
  var SCREEN = [1920, 1080];
  var MOST_PIXELS = 2500000;

  // The picture in a file, as a `data:` address. The engine reads it, turned the way it was taken.
  function picture(file) {
    return createImageBitmap(file).then(function (image) {
      var w = image.width;
      var h = image.height;
      var scale = Math.min(1, Math.max(SCREEN[0] / w, SCREEN[1] / h), Math.sqrt(MOST_PIXELS / (w * h)));
      var canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(w * scale));
      canvas.height = Math.max(1, Math.round(h * scale));
      var pen = canvas.getContext("2d");
      pen.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--bg-page").trim() || "#000000";
      pen.fillRect(0, 0, canvas.width, canvas.height);
      pen.imageSmoothingQuality = "high";
      pen.drawImage(image, 0, 0, canvas.width, canvas.height);
      image.close();
      return canvas.toDataURL("image/jpeg", 0.86);
    });
  }

  window.MB.newTab = { pattern: pattern, PATTERNS: Object.keys(PATTERNS), PRESETS: PRESETS, follows: follows, picture: picture };
})();
