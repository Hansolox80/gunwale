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

const TWO: &str = r#"
    var A = "https://a.example/", B = "https://b.example/page";
    show(1, A); same(ADDRESS.value, "a.example", "the first tab");
"#;

#[test]
fn the_bar_never_keeps_the_address_of_another_tab() {
    run(&format!(
        r#"{TWO}
        // Tabs are changed and closed with the keyboard while the bar has the focus.
        ADDRESS.focus(); wait(1); same(ADDRESS.selected, A, "the whole address, selected");
        show(2, B); same([ADDRESS.value, ADDRESS.selected], ["b.example/page", ""], "the other tab, its page has the keyboard");
        show(3, ""); same(ADDRESS.value, "", "a new tab is empty");
        show(4, "about:blank"); same(ADDRESS.value, "", "so is a blank page");
        // Rust asks for the focus of a new tab before it sends the tab.
        show(2, B); mb.focusAddress(); show(5, ""); wait(500); same(ADDRESS.value, "", "new tab, bar focused");
        // The page of the same tab changes after a click on it: the bar keeps its element focused.
        show(2, B); ADDRESS.focus(); wait(1); leave(); show(2, A); same(ADDRESS.value, "a.example", "a link followed on the page");
        wait(500); same(ADDRESS.value, "a.example", "and nothing late brings the old one back");
        enter(); wait(1); same(ADDRESS.value, A, "back in the bar: the full address");
        same(messages("saveDraft"), [], "nobody typed anything");
    "#
    ));
}

#[test]
fn erased_text_does_not_leak_to_other_tabs() {
    run(&format!(
        r#"{TWO}
        ADDRESS.focus(); wait(1); erase();
        same(messages("saveDraft"), [{{ cmd: "saveDraft", id: 1, field: "omnibox", text: "" }}], "erased is a draft");
        show(2, B); same(ADDRESS.value, "b.example/page", "the other tab shows its own address");
        show(3, ""); same(ADDRESS.value, "", "and a new tab nothing");
        show(1, A, {{ omniboxDraft: "" }}); same(ADDRESS.value, "", "still erased on the way back");
        wait(500); same(ADDRESS.value, "", "for as long as it takes");
    "#
    ));
}

#[test]
fn a_draft_belongs_to_its_tab_and_every_key_is_sent_at_once() {
    run(&format!(
        r#"{TWO}
        ADDRESS.focus(); wait(1); type("rust");
        same(messages("saveDraft").map(function (m) {{ return [m.id, m.text]; }}).pop(), [1, "rust"],
            "Rust has the last character before anything can close the tab");
        show(2, B); same(ADDRESS.value, "b.example/page", "not on the other tab");
        show(1, A, {{ omniboxDraft: "rust" }}); same(ADDRESS.value, "rust", "back again");
        ADDRESS.focus(); wait(1); type("y"); same(ADDRESS.value, "rusty", "typing goes on at the end");
        show(1, A, {{ omniboxDraft: "rust" }}); same(ADDRESS.value, "rusty", "an older snapshot changes nothing");
        leave(); wait(500); same(ADDRESS.value, "rusty", "looking at the page does not lose it");
        // A tab opened again with Ctrl+Shift+T has another id.
        show(9, B, {{ omniboxDraft: "half an add" }}); same(ADDRESS.value, "half an add", "opened again");
        ADDRESS.focus(); wait(1);
        same(messages("navigate"), [], "nothing opens by itself");
        paste("z".repeat(9000)); same(messages("saveDraft").pop().text.length, 8192, "drafts are bounded");
    "#
    ));
}

#[test]
fn enter_escape_and_a_real_navigation_end_the_draft() {
    run(&format!(
        r#"{TWO}
        var form = document.getElementById("omnibox"), last = function () {{ return messages("saveDraft").pop().text; }};
        ADDRESS.focus(); wait(1); type("b.example"); fire(form, "submit");
        same([last(), messages("navigate").pop().input], [null, "b.example"], "Enter");
        show(1, B); wait(500); same(ADDRESS.value, "b.example/page", "the new address");

        ADDRESS.focus(); wait(1); type("x"); press("Escape");
        same([last(), ADDRESS.value, messages("focusPage").length], [null, "b.example/page", 1], "Escape");

        ADDRESS.focus(); wait(1); type("x"); leave();
        mb.dropDraft(1, false); show(1, A); same(ADDRESS.value, "a.example", "a link on the page");
        enter(); wait(1); type("half"); sent.length = 0;
        mb.dropDraft(1, false); show(1, B); same(ADDRESS.value, "half", "a page that moves by itself while typing");
        same(last(), "half", "and Rust gets the text back");
        mb.dropDraft(1, true); show(1, A); same(ADDRESS.value, A, "Back or Forward");
        mb.dropDraft(7, true); same(ADDRESS.value, A, "a late answer about another tab");
    "#
    ));
}

#[test]
fn the_search_box_keeps_a_draft_for_each_tab() {
    run(r#"
        var last = function () { return messages("saveDraft").pop(); };
        show(1, "");
        fire(document.body, "keydown", { key: "k", ctrlKey: true, code: "KeyK" });
        same(document.activeElement.id, "ntp-query", "Ctrl+K goes to the search box");
        type("tea"); same(last(), { cmd: "saveDraft", id: 1, field: "search", text: "tea" }, "sent");
        show(2, ""); same(QUERY.value, "", "another new tab");
        show(1, "", { searchDraft: "tea" }); same(QUERY.value, "tea", "back");
        show(3, "https://a.example/"); show(1, "", { searchDraft: "tea" }); same(QUERY.value, "tea", "after a page");
        show(8, "", { searchDraft: "green tea" }); same(QUERY.value, "green tea", "opened again");
        same(document.activeElement.id, "ntp-query", "ready to go on");
        press("Escape"); same([QUERY.value, last().text], ["", null], "Escape");
        type("milk"); fire(document.getElementById("ntp-search"), "submit");
        same([QUERY.value, last().text, messages("navigate").pop().input], ["", null, "milk"], "Enter");
    "#);
}

#[test]
fn the_suggestion_list_follows_the_keyboard() {
    run(&format!(
        r#"{TWO}
        var asked = function () {{ return messages("suggest").map(function (m) {{ return m.text; }}); }};
        ADDRESS.focus(); wait(1); type("ca"); wait(100);
        // Escape before the answer arrives: the list must not open afterwards.
        press("Escape"); same(asked(), ["ca", ""], "cancelled while it was on its way");

        ADDRESS.focus(); wait(1); type("ca"); wait(100); mb.setSuggestions([{{ url: B }}, {{ url: A }}]);
        press("ArrowDown"); same(ADDRESS.value, A, "the arrows show the address");
        press("Escape"); same([ADDRESS.value, asked().pop()], ["ca", ""], "Escape closes the list, the text stays");
        type("m"); wait(100); mb.setSuggestions([{{ url: B }}]); same(asked().pop(), "cam", "typing brings it back");

        // A click on the page, or another window.
        leave(); wait(500); same(asked().pop(), "", "no list without the keyboard");
        enter(); wait(1); same([ADDRESS.value, ADDRESS.selected], ["cam", ""], "the text and the caret are still there");
        type("era"); wait(100); same([ADDRESS.value, asked().pop()], ["camera", "camera"], "and the list opens again");
        // The answer arrives when the page already has the keyboard.
        sent.length = 0; leave(); mb.setSuggestions([{{ url: B }}]); same(asked(), [""], "a late list closes");

        // Moving to a suggestion and leaving: the bar and Enter agree.
        enter(); type("!"); wait(100); mb.setSuggestions([{{ url: B }}, {{ url: A }}]); press("ArrowDown");
        mb.suggestionsClosed(); show(1, A); same(ADDRESS.value, A, "what was chosen stays");
    "#
    ));
}

#[test]
fn leaving_the_new_tab_page_shows_the_bar_at_rest_at_once() {
    run(r#"
        show(1, ""); ADDRESS.focus(); wait(1);
        show(2, "https://www.a.example/page");
        same([ADDRESS.value, ADDRESS.selected], ["a.example/page", ""], "not selected, not the full address");
        show(1, "", { omniboxDraft: "tea" }); ADDRESS.focus(); wait(300);
        same([ADDRESS.value, document.activeElement.id], ["tea", "address"], "the new tab keeps the bar");
    "#);
}

#[test]
fn the_new_tab_page_says_when_it_covers_the_window() {
    run(r#"
        var shown = function () { return messages("newTabShown").map(function (m) { return m.id; }); };
        var bar = document.getElementById("top"); bar.offsetHeight = 82;
        window.innerHeight = 82;
        show(1, "https://a.example/"); wait(100); same(shown(), [], "a site");
        show(2, ""); wait(100); same(shown(), [], "the view still has the height of the bar");
        window.innerHeight = 800; fire(window, "resize"); same(shown(), [], "not drawn yet");
        wait(40); same(shown(), [2], "drawn");
        show(2, ""); wait(100); same(shown(), [2], "once");
        // Gone before it was drawn.
        window.innerHeight = 82; show(3, ""); show(1, "https://a.example/");
        window.innerHeight = 800; fire(window, "resize"); wait(100); same(shown(), [2], "another tab is active");
        same("switching" in document.documentElement.dataset, false, "transitions are back");
    "#);
}

#[test]
fn no_tooltip_shows_over_an_open_panel() {
    run(r#"
        var star = document.getElementById("star"), downloads = document.getElementById("downloads");
        var tab = { id: 1, title: "One", state: "active" }, list = document.getElementById("tabs");
        function bar(active, card) {
            show(1, "https://a.example/", { tabs: [tab], bookmarked: true, downloads: { visible: true, active: active, progress: null },
                appearance: { layout: "standard", hoverCard: { enabled: card } } });
        }
        bar(0, false);
        var label = downloads.title, starred = star.title;
        same([!!label, !!starred, list.children[0].title], [true, true, "One"], "tooltips at rest");

        mb.quietTips(true);
        same([downloads.title, star.title, list.children[0].title], ["", "", ""], "a panel is open");
        bar(2, false); same(downloads.title, "", "a new label waits too");
        same(downloads.getAttribute("aria-label") !== label, true, "and screen readers get it");
        mb.quietTips(true);
        mb.quietTips(false);
        same([downloads.title, star.title, list.children[0].title], [downloads.getAttribute("aria-label"), starred, "One"], "back");

        // The preview card of a tab says it already.
        bar(0, true); same([list.children[0].title, downloads.title], ["", label], "the tab has a card");
        mb.quietTips(true); bar(0, false); mb.quietTips(false);
        same(list.children[0].title, "One", "no card, a tooltip again");
    "#);
}
