//! The import of the first setup, run by WebKit's script engine against the stand-in page of `top_bar`.
#![cfg(target_os = "linux")]

use javascriptcore::{Context, ContextExt, ExceptionExt};

const HELPERS: &str = r#"
  function el(id) { return document.getElementById(id); }
  function step(n) { DOTS[n - 1].click(); }
  function strong(id) { return el(id).classList.contains("primary") && !el(id).disabled && !el(id).hidden; }
  function text(key, more) { return MB.t(key, more); }
  function config(links) { return { appearance: {}, privacy: {}, performance: {}, quickLinks: links }; }
  mbReceive({ type: "state", config: config(["first"]) });
"#;

fn run(scenario: &str) {
    for (language, _) in gunwale::i18n::available_languages() {
        let texts = std::fs::read_to_string(format!("ui/locales/{language}.json")).expect("the texts");
        let start = format!(
            "var FIELDS = {{}}, MB_I18N = {texts}, MB_META = {{ language: '{language}', platform: 'linux', scheme: 'x', hosts: [] }};"
        );
        let page = r#"
          var DOTS = [1, 2, 3, 4, 5].map(function (n) {
            var dot = document.createElement("button");
            dot.dataset.stepDot = String(n);
            return dot;
          });
          var ways = ["w-back", "w-next", "w-finish", "welcome-skip", "w-scan-browsers"];
          var others = document.querySelectorAll;
          document.querySelectorAll = function (q) {
            if (q.indexOf("[data-step-dot]") < 0) return others(q);
            return q === "[data-step-dot]" ? DOTS : DOTS.concat(ways.map(function (id) { return document.getElementById(id); }));
          };
          var plain = Element.prototype.setAttribute;
          Element.prototype.setAttribute = function (k, v) {
            plain.call(this, k, v);
            if (k.indexOf("data-") === 0) this.dataset[k.slice(5).replace(/-./g, function (m) { return m[1].toUpperCase(); })] = String(v);
          };
        "#;
        let context = Context::new();
        for (name, code) in [
            ("texts", &*start),
            ("dom.js", include_str!("top_bar/dom.js")),
            ("page", page),
            ("common.js", include_str!("../ui/shared/common.js")),
            ("default_browser.js", include_str!("../ui/pages/default_browser.js")),
            ("welcome.js", include_str!("../ui/pages/welcome.js")),
            ("helpers", HELPERS),
            ("scenario", scenario),
        ] {
            let _ = context.evaluate_with_source_uri(code, name, 1);
            if let Some(e) = context.exception() {
                let file = e.source_uri().unwrap_or_default();
                panic!("{language}: {file}:{}: {}", e.line_number(), e.message().unwrap_or_default());
            }
        }
    }
}

/// In 1.0-b8 the browser was chosen, its bookmarks were counted, and "Next" went on without them.
#[test]
fn going_on_without_the_import_is_said() {
    run(r#"
        same(strong("w-next"), true, "the other steps have their Next");
        step(4);
        same(messages("detectBrowsers").length, 1, "it looks by itself");
        mbReceive({ type: "browsers", browsers: [] });
        same([el("w-next").textContent, strong("w-next")], [text("welcome.next"), true], "nothing to import");
        mbReceive({ type: "browsers", browsers: [{ id: "a", name: "Brave" }, { id: "b", name: "Opera" }] });
        same([strong("w-import-btn"), strong("w-next")], [true, false], "the strong button imports");
        same(el("w-next").textContent, text("welcome.nextWithout"), "and the other says what it does");
        step(3); same([el("w-next").textContent, strong("w-next")], [text("welcome.next"), true], "only in that step");
        step(4); el("w-import-btn").click();
        same(messages("importFromBrowser").map(function (m) { return m.browserId; }), ["a"], "one import");
        el("w-import-btn").click();
        same(messages("importFromBrowser").length, 1, "and not a second one");
        same(["w-next", "w-back", "welcome-skip", "w-scan-browsers"].some(function (id) { return !el(id).disabled; }) || !DOTS[4].disabled,
            false, "nobody leaves before the answer");
        mbReceive({ type: "importResult", ok: false, error: "Why." });
        same([el("w-import-status").hidden, el("w-import-status").textContent.indexOf("Why.") > 0], [false, true], "the failure is shown");
        same([strong("w-import-btn"), el("w-next").disabled, el("w-next").textContent], [true, false, text("welcome.nextWithout")], "try again, or go on");
        el("w-import-btn").click();
        mbReceive({ type: "importResult", ok: true, bookmarksImported: 2, historyImported: 5, quickLinksAdded: 1, bookmarksSkipped: 3, warning: "Not all." });
        var said = el("w-import-status").textContent;
        same([strong("w-next"), el("w-next").textContent, strong("w-import-btn")], [true, text("welcome.next"), false], "done");
        same([said.indexOf(text("settings.migration.duplicatesSkipped") + ": 3") > 0, said.indexOf("Not all.") > 0], [true, true], "with what was left out");
    "#);
}

/// Texts of a wait stood there for 18 to 48 ms, and the buttons under them jumped twice (recorded in
/// WebView2 with a profile of Opera). Every state of the texts is looked at here, one ms after the other.
#[test]
fn no_text_is_gone_before_it_can_be_read() {
    run(r#"
        var BROWSERS = [{ id: "a", name: "Opera" }, { id: "b", name: "Opera GX" }];
        var hint = function () { return el("w-browsers-hint").textContent; };
        // The texts of `read`, with how long each one was there.
        function record(read, steps) {
          var seen = [], from = now;
          var look = function () { var t = read(); if (!seen.length || seen[seen.length - 1][0] !== t) seen.push([t, now]); };
          look();
          steps.forEach(function (step) { if (typeof step === "number") for (var i = 0; i < step; i++) { wait(1); look(); } else { step(); look(); } });
          return seen.map(function (s, i) { return [s[0], (i + 1 < seen.length ? seen[i + 1][1] : now) - s[1]]; });
        }
        var scanned = function () { mbReceive({ type: "browsers", browsers: BROWSERS }); };
        var counted = function (id, n) { return function () { mbReceive({ type: "browserPreview", preview: { browserId: id, bookmarksCount: n } }); }; };
        var texts = function (seen) { return seen.map(function (s) { return s[0]; }); };

        same(el("w-step-4").classList.contains("waits"), true, "nothing shows before the first answer");
        same(texts(record(hint, [function () { step(4); }, 18, scanned, 48, counted("a", 2), 3000])), [""], "a quick answer brings no text");
        same([el("w-step-4").classList.contains("waits"), el("w-count-bookmarks").textContent], [false, "2"], "all of it is there");

        // Clicked again and again: one question, and the browsers stay where they are.
        var before = messages("detectBrowsers").length;
        var again = function () { el("w-scan-browsers").click(); };
        same(texts(record(hint, [again, again, 5, again, 20, scanned, 2000])), [""], "nor does looking again");
        same([messages("detectBrowsers").length - before, el("w-browser-cards").hidden], [1, false], "asked once");

        // Another browser: its rows stay, only the numbers change.
        el("w-browser-cards").children[1].click();
        same([el("w-preview-grid").hidden, el("w-count-bookmarks").textContent], [false, "2"], "the rows don't go away");
        counted("b", 7)();
        same(el("w-count-bookmarks").textContent, "7", "the new number");

        // A slow computer: one text, and long enough.
        var slow = record(hint, [again, 700, scanned, 3000]);
        same(texts(slow), ["", text("settings.migration.detecting"), ""], "one text of the wait");
        same(slow[1][1] >= 1000, true, "it can be read: " + slow[1][1]);

        // The import says one thing, whatever it is at.
        el("w-import-progress").hidden = true; // as in the page
        var bar = function () { return el("w-import-progress").hidden; };
        var stages = ["reading", "history", "search", "saving"].map(function (stage) { return function () { mbReceive({ type: "importProgress", stage: stage, percent: 50 }); }; });
        var done = function () { mbReceive({ type: "importResult", ok: true }); };
        same(texts(record(bar, [function () { el("w-import-btn").click(); }].concat(stages, [90, done, 2000]))), [true], "a quick one shows no bar");
        var long = record(bar, [function () { el("w-import-btn").click(); }, 500].concat(stages, [done, 2000]));
        same([texts(long), long[1][1] >= 1000], [[true, false, true], true], "a long one does, and doesn't blink");
    "#);
}

/// The row says only what the system answered, and the button never asks twice for one wait.
#[test]
fn the_default_browser_is_what_the_system_says() {
    run(r#"
        var place = el("default-browser-state"), button = el("default-browser");
        var said = function (links, way, more) {
          var standing = Object.assign({ links: links, files: links, way: way }, more);
          mbReceive({ type: "defaultBrowser", standing: standing, unchanged: !!standing.unchanged });
          return [place.textContent, button.hidden];
        };
        var t = function () { return Array.from(arguments).map(function (key) { return text("settings.startup." + key); }).join(" "); };
        same(messages("getDefaultBrowser").length, 1, "the system is asked");
        same(place.textContent, "", "and nothing is claimed before it answers");
        same(said(false, "settings"), [t("isNotDefault", "defaultInSettings"), false], "Windows, installed");
        same(button.textContent, t("openSystemSettings"), "the button says where it goes");

        button.click(); button.click(); button.click();
        same(messages("makeDefaultBrowser").length, 1, "one request for many clicks");
        same([place.textContent, button.hidden], [t("isNotDefault", "defaultInSettings"), false], "nothing changes on a click");
        fire(window, "focus");
        same(messages("getDefaultBrowser").length, 2, "back from the settings of the system: asked again");
        same(said(true, "settings"), [t("isDefault"), true], "it was chosen");
        same(said(false, "settings"), [t("isNotDefault", "defaultInSettings"), false], "and taken back outside");

        same(said(false, "installed"), [t("isNotDefault", "notListed"), true], "a copy that Windows doesn't list has no button that pretends");
        same(said(false, "asks", { unchanged: true }), [t("isNotDefault", "defaultUnchanged"), false], "the person kept the other one");
        same(said(false, "repairs"), [t("isNotDefault", "defaultMoved"), false], "an AppImage that was moved");
        same(said(true, "sets", { files: false }), [t("isDefault", "defaultFilesElsewhere"), false], "links but not files");
        same(said(true, "asks", { files: null }), [t("isDefault"), true], "a system that says nothing of files");
        same(said(null, "settings")[0], t("defaultUnknown", "defaultInSettings"), "no answer is no yes");
        same(messages("makeDefaultBrowser").length, 1, "nothing is changed by itself");
    "#);
}

/// Every change of the setup saves all settings: with the older ones it took back the links and the
/// search engines that the import had brought.
#[test]
fn a_change_after_the_import_keeps_what_it_brought() {
    run(r#"
        step(4);
        mbReceive({ type: "browsers", browsers: [{ id: "a", name: "Brave" }] });
        el("w-import-btn").click();
        mbReceive({ type: "state", config: config(["first", "imported"]) });
        mbReceive({ type: "importResult", ok: true });
        step(3); el("w-sleep-after").value = "1h"; fire(el("w-sleep-after"), "change");
        same(messages("saveConfig").map(function (m) { return m.config.quickLinks; }).pop(), ["first", "imported"], "both are kept");
    "#);
}

/// The setup imports without asking what: Settings, which asks, starts from the same.
#[test]
fn both_screens_import_the_same() {
    let (setup, settings) = (include_str!("../ui/pages/welcome.js"), include_str!("../ui/pages/settings.html"));
    let kinds = [
        ("bookmarks", "imp-bookmarks"),
        ("preserveFolders", "imp-preserve-folders"),
        ("history", "imp-history"),
        ("quickLinks", "imp-quicklinks"),
        ("searchEngines", "imp-search-engines"),
        ("tabs", "imp-tabs"),
    ];
    for (kind, id) in kinds {
        assert!(setup.contains(&format!("{kind}: true")), "{kind} in the setup");
        assert!(settings.contains(&format!("id=\"{id}\" checked")), "{kind} in Settings");
    }
    assert!(setup.contains(r#"historyRange: "days90""#) && settings.contains(r#"value="days90" data-i18n="settings.migration.range90d" selected"#));
}
