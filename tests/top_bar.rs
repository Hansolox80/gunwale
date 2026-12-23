//! The real scripts of the top bar, run by WebKit's script engine against a stand-in page
//! (`top_bar/dom.js`): no window and no display needed. The scripts are the same on every system.
#![cfg(target_os = "linux")]

use javascriptcore::{Context, ContextExt, ExceptionExt};

/// Fields of `ui/chrome/index.html` with their `maxlength`, so the page and the tests agree.
fn fields() -> String {
    let html = include_str!("../ui/chrome/index.html");
    ["address", "ntp-query"]
        .map(|id| {
            let tag = html.split(&format!("<input id=\"{id}\"")).nth(1).expect("the field exists");
            let max = tag.split("maxlength=\"").nth(1).and_then(|t| t.split('"').next()).expect("it has a limit");
            format!("\"{id}\":{max}")
        })
        .join(",")
}

/// Load the top bar and run `scenario`, which throws when something is wrong.
fn run(scenario: &str) {
    let context = Context::new();
    let state = r#"
        var ADDRESS = document.getElementById("address"), QUERY = document.getElementById("ntp-query");
        // What Rust sends: the tab that shows, its address and what else a scenario needs.
        function show(id, url, more) {
            mb.update(Object.assign({
                tabs: [], activeId: id, url: url, security: "none",
                appearance: { layout: "standard" }, groups: [], pinnedTabGroups: [], bookmarksBar: [],
                newTab: url ? null : { quickLinks: [], prefs: {}, notes: "" },
            }, more));
        }
    "#;
    let steps = [
        ("fields", &*format!("var FIELDS = {{{}}};", fields())),
        ("dom.js", include_str!("top_bar/dom.js")),
        ("shortcuts.js", include_str!("../ui/shared/shortcuts.js")),
        ("common.js", include_str!("../ui/shared/common.js")),
        ("ntp.js", include_str!("../ui/chrome/ntp.js")),
        ("app.js", include_str!("../ui/chrome/app.js")),
        ("state", state),
        ("scenario", scenario),
    ];
    for (name, code) in steps {
        let _ = context.evaluate_with_source_uri(code, name, 1);
        if let Some(e) = context.exception() {
            let file = e.source_uri().unwrap_or_default();
            panic!("{file}:{}: {}", e.line_number(), e.message().unwrap_or_default());
        }
    }
}

#[test]
fn a_huge_paste_is_cut_before_the_engine_sees_it_and_is_never_sent() {
    run(r#"
        show(1, "https://a.example/");
        ADDRESS.focus(); wait(1);
        var megabyte = "word\r\n".repeat(200000);
        paste(megabyte); wait(500);
        same(ADDRESS.value.length <= 16384 && ADDRESS.value.length > 13000, true, "cut to the field's limit");
        same(/[\r\n]/.test(ADDRESS.value), false, "one line");
        same(messages("suggest").map(function (m) { return m.text; }), [""], "the list closes, nothing is searched");
        same(sent.every(function (m) { return JSON.stringify(m).length < 9000; }), true, "no huge message while typing");
        type("x"); wait(500);
        same(messages("suggest").every(function (m) { return m.text === ""; }), true, "still nothing after one more key");
        press("Enter"); fire(document.getElementById("omnibox"), "submit");
        same(messages("navigate")[0].input.length > 13000, true, "Enter opens what the bar shows");
    "#);
}

#[test]
fn a_normal_paste_stays_with_the_engine_and_brings_suggestions() {
    run(r#"
        show(1, "https://a.example/");
        ADDRESS.focus(); wait(1);
        paste("rust lang"); wait(500);
        same(ADDRESS.value, "rust lang", "pasted over the selected address");
        same(messages("suggest").map(function (m) { return m.text; }), ["rust lang"], "searched once");
    "#);
}

#[test]
fn every_text_field_has_a_limit_except_long_text_areas() {
    run(r#"
        show(1, "");
        QUERY.focus(); paste("é😀".repeat(400000));
        same(QUERY.value.length <= 16384 && QUERY.value.length > 16000, true, "search box");
        same(/[\ud800-\udbff]$/.test(QUERY.value), false, "never half an emoji");
        var find = new Element("input"); find.focus(); paste("y".repeat(1000000));
        same(find.value.length, 4096, "a field without a limit of its own");
        same(find.maxLength, 4096, "and typing or dropping cannot pass it");
        var rules = new Element("textarea"); rules.focus(); paste("z".repeat(1000000));
        same(rules.value.length, 1000000, "lists of rules can be long");
    "#);
}

#[test]
fn the_login_detector_never_copies_huge_values() {
    let script = gunwale::autofill::build_login_detector_script("secret");
    for costly in ["Listener(\"input\"", "Listener(\"paste\"", "Listener(\"change\"", "MutationObserver"] {
        assert!(!script.contains(costly), "the detector must not run while a page's field changes: {costly}");
    }
    run(&format!(
        r#"
        webkit = {{ messageHandlers: {{ ipc: ipc }} }};
        location = {{ protocol: "https:", origin: "https://a.example" }};
        getComputedStyle = function () {{ return {{}}; }};
        function field(type, value) {{
            var el = new Element("input"); el.setAttribute("type", type); el._value = value; el.offsetWidth = 10;
            el.closest = function () {{ return null; }};
            return el;
        }}
        function submit(name, password) {{
            var form = new Element("form"), fields = [field("text", name), field("password", password)];
            form.querySelectorAll = function (q) {{ return q === "input" ? fields : q.includes("password") ? [fields[1]] : []; }};
            sent.length = 0; now += 5000; fire(form, "submit", {{ isTrusted: true }}); wait(1000);
            return messages("loginEvent").filter(function (m) {{ return m.kind === "submitted"; }})
                .map(function (m) {{ return [m.username, m.password]; }});
        }}
        Date.now = function () {{ return now; }};
        {script}
        same(submit("ana", "pw"), [["ana", "pw"]], "a normal login");
        same(submit("x".repeat(1000000), "pw"), [["", "pw"]], "a huge name is ignored");
        same(submit("ana", "x".repeat(1000000)), [], "a huge password is no login");
    "#
    ));
}
