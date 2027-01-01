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

fn run_all(steps: &[(&str, &str)]) {
    let context = Context::new();
    for (name, code) in steps {
        let _ = context.evaluate_with_source_uri(code, name, 1);
        if let Some(e) = context.exception() {
            let file = e.source_uri().unwrap_or_default();
            panic!("{file}:{}: {}", e.line_number(), e.message().unwrap_or_default());
        }
    }
}

/// Load the top bar and run `scenario`, which throws when something is wrong.
fn run(scenario: &str) {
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
    run_all(&[
        ("fields", &*format!("var FIELDS = {{{}}};", fields())),
        ("dom.js", include_str!("top_bar/dom.js")),
        ("common.js", include_str!("../ui/shared/common.js")),
        ("newtab.js", include_str!("../ui/shared/newtab.js")),
        ("ntp.js", include_str!("../ui/chrome/ntp.js")),
        ("reorder.js", include_str!("../ui/chrome/reorder.js")),
        ("app.js", include_str!("../ui/chrome/app.js")),
        ("state", state),
        ("scenario", scenario),
    ]);
}

/// WebKit draws a cursor twice a second for as long as it blinks. Only that of the bar is ours to stop.
#[test]
fn the_cursor_of_the_bar_does_not_blink_where_the_engine_cannot_let_it_rest() {
    run(r#"
        var told = function () { return messages("caretRests").map(function (m) { return m.on; }); };
        same(told(), [true], "the bar has the keyboard at the start");
        show(1, "https://a.example/"); ADDRESS.focus(); leave();
        same(told(), [true, false], "a page has it: its cursor blinks as the person chose");
        enter(); type("a"); wait(6000);
        same(told(), [true, false, true], "and once more for the bar, not for each letter");
    "#);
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
        same(messages("suggest").map(function (m) { return m.text; }), [], "nothing is searched");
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

/// WebView2 writes the fields of our pages to its files unless they look like a code for one use.
#[test]
fn the_engine_of_windows_never_keeps_what_is_typed_here() {
    run(r#"
        MB.meta.platform = "linux";
        ADDRESS.focus();
        same(ADDRESS.getAttribute("autocomplete"), null, "the other engines keep nothing");
        MB.meta.platform = "windows";
        [QUERY, ADDRESS].forEach(function (field) {
            field.focus();
            same(field.getAttribute("autocomplete"), "one-time-code", field.id);
        });
        var made = document.createElement("textarea");
        fire(made, "focusin");
        same(made.getAttribute("autocomplete"), "one-time-code", "a field made later");
        var box = document.createElement("input");
        box.type = "checkbox";
        fire(box, "focusin");
        same(box.getAttribute("autocomplete"), null, "no text, nothing to keep");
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

#[test]
fn the_text_cursor_rests_when_nobody_types() {
    run(r#"
        show(1, "https://a.example/");
        var rests = function () { return document.body.classList.contains("caret-rests"); };
        fire(document, "focusin"); ADDRESS.focus(); wait(4900);
        same(rests(), false, "it blinks at first");
        fire(document, "keydown", { key: "a", code: "KeyA" }); wait(4900);
        same(rests(), false, "each key starts again");
        wait(200); same(rests(), true, "then it rests");
        fire(document, "input"); same(rests(), false, "and blinks with the next letter");
    "#);
}

#[test]
fn calls_work_and_sites_do_not_learn_the_local_address() {
    use gunwale::privacy::{PrivacySettings, SiteException, build_protection_script};
    let script = |settings: PrivacySettings| build_protection_script(&settings, Some("a.example"), 1);
    let scenario = |script: &str, relay: &str| {
        format!(
            r#"
        RTCIceCandidate = function (init) {{ Object.assign(this, init); }};
        RTCPeerConnection = function (config) {{ this.config = config; }};
        RTCPeerConnection.prototype = {{
            setConfiguration: function (config) {{ this.config = config; }},
            addEventListener: function (type, f) {{ this.f = f; }},
            get localDescription() {{ return {{ type: "offer", sdp: SDP }}; }},
        }};
        window.RTCPeerConnection = RTCPeerConnection;
        var PUBLIC = "candidate:2 1 udp 1 203.0.113.9 6000 typ srflx raddr ", END = " generation 0";
        var SDP = ["v=0", "c=IN IP4 192.168.0.7", "a=candidate:1 1 udp 1 192.168.0.7 5000 typ host",
            "a=" + PUBLIC + "192.168.0.7 rport 5000" + END].join("\r\n");
        {script}
        var pc = new window.RTCPeerConnection({{ iceServers: [1] }}), told = [];
        same([pc.config.iceServers, pc.config.iceTransportPolicy || ""], [[1], "{relay}"], "the way of the call");
        pc.addEventListener("icecandidate", function (e) {{ told.push(e.candidate && e.candidate.candidate); }});
        ["candidate:1 1 udp 1 192.168.0.7 5000 typ host", "candidate:1 1 udp 1 x-y.local 5000 typ host",
            PUBLIC + "192.168.0.7 rport 5000" + END].forEach(function (text) {{
            pc.f({{ candidate: new RTCIceCandidate({{ candidate: text, sdpMid: "0" }}) }});
        }});
        pc.f({{ candidate: null }});
        same(told, [PUBLIC + "0.0.0.0 rport 0" + END, null], "the public address and the end");
        same(pc.localDescription.sdp.split("\r\n"), ["v=0", "c=IN IP4 0.0.0.0",
            "a=" + PUBLIC + "0.0.0.0 rport 0" + END], "the description");
    "#
        )
    };
    run(&scenario(&script(PrivacySettings::standard()), ""));
    // Who asked for it sends calls through a relay, whatever the other protections are.
    let relay = |on, settings| PrivacySettings { webrtc_relay_only: on, ..settings };
    for (settings, way) in [
        (PrivacySettings::strict(), "relay"),
        (relay(true, PrivacySettings::standard()), "relay"),
        (relay(false, PrivacySettings::strict()), ""),
    ] {
        run(&scenario(&script(settings), way));
    }
    let mut trusted = PrivacySettings::strict();
    trusted.set_site_exception("a.example", SiteException { allow_fingerprinting: true, ..Default::default() });
    run(&scenario(&script(trusted), ""));
}

/// The view was made for another site, so the script itself looks where it is. A frame of that page in
/// another site learns nothing.
#[test]
fn the_sign_in_page_of_google_sees_the_device_as_it_is() {
    use gunwale::privacy::{PrivacySettings, SIGN_IN_OF_GOOGLE, build_protection_script};
    let script = build_protection_script(&PrivacySettings::strict(), Some("www.youtube.com"), 1);
    let page = |site: &str| format!(r#"{{ location: {{ origin: "https://{site}" }} }}"#);
    let of_another_site = r#"{ get location() { return { get origin() { throw new Error("another site"); } }; } }"#;
    for (site, top, cores) in [
        ("www.youtube.com", page("www.youtube.com"), 4),
        (SIGN_IN_OF_GOOGLE, page(SIGN_IN_OF_GOOGLE), 16),
        (SIGN_IN_OF_GOOGLE, of_another_site.to_owned(), 4),
        ("ads.example", of_another_site.to_owned(), 4),
    ] {
        run(&format!(
            r#"
            Navigator = function () {{}};
            Navigator.prototype = {{
                get hardwareConcurrency() {{ return 16; }},
                get plugins() {{ return ["PDF Viewer"]; }},
            }};
            navigator = new Navigator();
            origin = "https://{site}";
            top = {top};
            {script}
            same([navigator.hardwareConcurrency, navigator.plugins.length], [{cores}, 1], "{site}");
        "#
        ));
    }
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
        press("Escape"); same(asked(), ["c", "ca", ""], "cancelled while it was on its way");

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

/// What the storage knows, and Rust's answer to every question about it.
const KNOWN: &str = r#"
    var A = "https://a.example/", GITHUB = { text: "github.com", url: "https://github.com/" };
    var KNOWN = ["github.com", "gitlab.example", "example.org/page"];
    var bar = function () { return [ADDRESS.value, ADDRESS.selected]; };
    var asks = function () { return messages("suggest"); };
    var opened = function () { return (messages("navigate").pop() || {}).input; };
    var drafts = function () { return messages("saveDraft").map(function (m) { return m.text; }); };
    function answer() {
        var ask = asks().pop();
        var found = ask.inline && KNOWN.find(function (k) { return k !== ask.text && k.startsWith(ask.text.toLowerCase()); });
        var rows = found ? [{ url: "https://" + found }] : [];
        mb.setSuggestions(rows.concat([{ url: "https://search.example/?q=" + ask.text }, { url: "https://other.example/" }]),
            found ? { text: ask.text + found.slice(ask.text.length), url: "https://" + found + "/" } : null, ask.text);
    }
    function enterKey() { if (!press("Enter").prevented) fire(document.getElementById("omnibox"), "submit"); }
    show(1, A); ADDRESS.focus(); wait(1);
"#;

fn completes(scenario: &str) {
    run(&format!("{KNOWN}{scenario}"));
}

#[test]
fn a_known_address_is_completed_from_the_first_letter() {
    completes(
        r#"
        type("g"); same(bar(), ["g", ""], "the letter shows at once"); same(asks().length, 1, "asked without a pause");
        answer(); same(bar(), ["github.com", "ithub.com"], "the rest is selected");
        type("i"); same(bar(), ["github.com", "thub.com"], "the next letter needs no answer: no flicker");
        answer(); same(bar(), ["github.com", "thub.com"], "and the answer changes nothing");
        type("tl"); same(bar(), ["gitl", ""], "another address");
        answer(); same(bar(), ["gitlab.example", "ab.example"], "completed again");
        show(1, A, { omniboxDraft: "gitl" }); same(bar(), ["gitlab.example", "ab.example"], "news of the tab leaves it alone");
        enterKey(); same(opened(), "https://gitlab.example/", "Enter opens the completed address");
        same(drafts().pop(), null, "and ends the draft");
    "#,
    );
}

#[test]
fn an_answer_for_older_text_is_ignored() {
    completes(
        r#"
        type("g"); answer(); type("i");
        mb.setSuggestions([{ url: "https://gone.example/" }], { text: "gone.example", url: "https://gone.example/" }, "g");
        same(bar(), ["github.com", "thub.com"], "the answer for g comes after gi");
        type("x"); answer(); same(bar(), ["gix", ""], "nothing known"); enterKey(); same(opened(), "gix", "opens what was typed");
    "#,
    );
}

#[test]
fn backspace_and_delete_erase_without_completing_again() {
    completes(
        r#"
        type("git"); answer(); same(bar(), ["github.com", "hub.com"], "completed");
        backspace(); same([bar(), asks().pop().inline], [["git", ""], false], "only the completed part goes");
        answer(); same(bar(), ["git", ""], "and does not come back");
        backspace(); answer(); same(bar(), ["gi", ""], "then the letters");
        enterKey(); same(opened(), "gi", "Enter opens what the bar shows");
        ADDRESS.focus(); wait(1); type("git"); answer(); backspace(); answer();
        type("h"); answer(); same(bar(), ["github.com", "ub.com"], "a new letter completes again");
        insert(ADDRESS, "", "deleteContentForward"); same(bar(), ["gith", ""], "Delete does the same");
        type("u"); insert(ADDRESS, "", "historyUndo"); same(asks().pop().inline, false, "so does Undo");
    "#,
    );
}

#[test]
fn the_draft_never_has_the_completed_part() {
    completes(
        r#"
        type("git"); answer(); same(ADDRESS.value, "github.com", "completed");
        same(drafts(), ["g", "gi", "git"], "only what was typed");
        // Ctrl+T, then back; and Ctrl+Shift+T, which gives the tab another id.
        show(2, "https://b.example/"); same(ADDRESS.value, "b.example", "nothing of the other tab");
        show(1, A, { omniboxDraft: "git" }); same(bar(), ["git", ""], "typed text only");
        show(9, A, { omniboxDraft: "git" }); same(bar(), ["git", ""], "opened again");
        ADDRESS.focus(); wait(1); type("h"); answer(); same(ADDRESS.value, "github.com", "completes from there");
        leave(); wait(500); same([ADDRESS.value, drafts().pop()], ["gith", "gith"], "leaving the bar keeps what was typed");
    "#,
    );
}

#[test]
fn the_keyboard_accepts_walks_and_gives_up() {
    completes(
        r#"
        ["ArrowRight", "End"].forEach(function (key) {
            erase(); type("git"); answer();
            same(press(key).prevented, true, key);
            same([bar(), drafts().pop(), asks().pop().inline], [["github.com", ""], "github.com", false], key + " accepts");
            type("/x"); same(ADDRESS.value, "github.com/x", "and typing goes on after it");
        });
        erase(); type("git"); answer(); press("Home"); same(drafts().pop(), "github.com", "moving the caret back accepts too");

        erase(); type("git"); answer();
        press("ArrowDown"); same(bar(), ["https://search.example/?q=git", ""], "down the list");
        press("ArrowDown"); same(ADDRESS.value, "https://other.example/", "further");
        press("ArrowDown"); same(bar(), ["github.com", "hub.com"], "around to the completed address");
        press("ArrowUp"); same(ADDRESS.value, "https://other.example/", "and up");
        enterKey(); same(opened(), "https://other.example/", "Enter opens the row");

        ADDRESS.focus(); wait(1); type("git"); answer();
        press("Escape"); same([bar(), asks().pop().text], [["git", ""], ""], "Escape: the text stays, the list and the rest go");
        press("Escape"); same(drafts().pop(), null, "again: the address of the page");
    "#,
    );
}

#[test]
fn accents_and_input_methods_are_never_interrupted() {
    completes(
        r#"
        fire(ADDRESS, "compositionstart"); insert(ADDRESS, "g", "insertCompositionText");
        same(asks().pop().inline, false, "still composing");
        mb.setSuggestions([], GITHUB, "g"); same(bar(), ["g", ""], "the bar is left alone");
        fire(ADDRESS, "compositionend"); same(asks().pop().inline, true, "done");
        answer(); same(bar(), ["github.com", "ithub.com"], "now it completes");
        fire(ADDRESS, "compositionstart"); press("ArrowRight"); same(ADDRESS.selected, "ithub.com", "keys belong to the input method");
    "#,
    );
}

#[test]
fn pasted_text_is_never_completed() {
    completes(
        r#"
        erase(); paste("git"); same(asks().pop().inline, false, "a short paste only gets suggestions"); answer();
        same(bar(), ["git", ""], "as pasted");
        erase(); sent.length = 0; paste("g".repeat(513)); wait(500);
        same(asks(), [], "a long one is not even searched");
        type("i"); same(asks(), [], "nor with one more letter");
    "#,
    );
}

#[test]
fn a_letter_of_another_case_keeps_the_completed_address() {
    completes(
        r#"
        type("G"); answer(); same(bar(), ["Github.com", "ithub.com"], "typed letters stay");
        type("IT"); same(bar(), ["GIThub.com", "hub.com"], "in a host");
        enterKey(); same(opened(), "https://github.com/", "the address is right");
        ADDRESS.focus(); wait(1); type("example.org/p"); answer(); same(ADDRESS.value, "example.org/page", "a page");
        backspace(); backspace(); type("P"); same(bar(), ["example.org/P", ""], "a path has its case");
    "#,
    );
}

#[test]
fn addresses_are_completed_only_when_the_setting_is_on() {
    completes(
        r#"
        show(1, A, { appearance: { layout: "standard", inlineCompletion: false } });
        type("g"); same(asks().pop().inline, false, "nothing to complete is asked for"); answer();
        same(bar(), ["g", ""], "only what was typed");
        show(1, A, { appearance: { layout: "standard", inlineCompletion: true } });
        type("i"); same(asks().pop().inline, true, "on again");
    "#,
    );
}

#[test]
fn the_lock_never_stands_next_to_text_that_is_being_typed() {
    run(r#"
        var sign = document.getElementById("security"), look = { layout: "standard" };
        var shown = function () { return [sign.dataset.state, sign.hidden]; };
        show(1, "https://a.example/", { security: "secure", appearance: look }); same(shown(), ["secure", false], "a site");
        ADDRESS.focus(); wait(1); same(shown(), ["secure", false], "its address, selected");
        type("tea"); same(shown(), ["none", false], "a search");
        press("Escape"); wait(1); same(shown(), ["secure", false], "the site again");
        // Without the search sign, the lock stays.
        look = { layout: "standard", showEngineIcon: false };
        show(1, "https://a.example/", { security: "secure", appearance: look }); same(shown(), ["secure", false], "the lock is no search sign");
        ADDRESS.focus(); wait(1); type("tea"); same(shown()[1], true, "no sign while typing");
        press("Escape"); wait(1); show(2, "", { appearance: look }); same(shown()[1], true, "nor in a new tab");
    "#);
}

#[test]
fn the_narrow_sidebar_opens_while_the_pointer_rests_on_it() {
    run(r#"
        var bar = document.getElementById("sidebar"), root = document.documentElement;
        var asked = function () { return messages("openSidebar").map(function (m) { return m.on; }); };
        function narrow(more) {
            show(1, "https://a.example/", { sidebarWidth: 48, appearance: Object.assign({ layout: "sidebarLeft", sidebarCollapsed: true,
                hoverExpandSidebar: true, sidebarWidth: 224 }, more) });
        }
        var look = function () {
            return ["sidebarRail", "sidebarOpen", "sidebarClosing", "sidebarCollapsed"].filter(function (n) { return n in root.dataset; }).join();
        };
        var widths = function () { return ["--sidebar-w", "--drawer-w"].map(function (n) { return root.style.getPropertyValue(n); }); };
        narrow(); same([look(), widths()], ["sidebarRail", ["48px", "224px"]], "narrow, and laid out open");
        fire(bar, "pointerenter"); wait(60); fire(bar, "pointerleave"); wait(500); same(asked(), [], "the pointer only passed");
        fire(bar, "pointerenter"); wait(95); same([asked(), look()], [[], "sidebarRail,sidebarOpen"], "drawn before it is seen");
        wait(60); same([asked(), widths()], [[true], ["48px", "224px"]], "open, and the page stays where it is");
        narrow(); same([asked(), look()], [[true], "sidebarRail,sidebarOpen"], "news of the tabs leave it open");
        fire(bar, "pointerleave"); wait(100); fire(bar, "pointerenter"); wait(500); same(asked(), [true], "back in time");
        fire(bar, "pointerleave"); wait(175); same([asked(), look()], [[true, false], "sidebarRail,sidebarClosing"], "it closes with its names");
        wait(200); same(look(), "sidebarRail", "closed");
        fire(bar, "pointerenter"); wait(150); narrow({ layout: "standard" });
        same([asked(), look()], [[true, false, true, false], "sidebarCollapsed"], "the tabs went to the top meanwhile");
        narrow({ hoverExpandSidebar: false }); fire(bar, "pointerenter"); wait(500);
        same([asked().length, look()], [4, "sidebarCollapsed"], "turned off");
        // A menu of a tab takes the pointer away. The names stay until it closes.
        narrow(); fire(bar, "pointerenter"); wait(150); mb.quietTips(true); fire(bar, "pointerleave"); wait(1000);
        same(asked().length, 5, "open with its menu"); mb.quietTips(false); wait(250); same(asked().length, 6, "and closed after it");
    "#);
}

#[test]
fn a_preset_brings_its_page_and_leaves_a_background_of_the_person() {
    run(r#"
        var NT = MB.newTab;
        var fresh = { page: "own", backgroundMode: "solid", pattern: "dots", showBrand: true, showClock: false, showDate: false,
            showGreeting: false, showSearch: true, showLinks: true, showSummary: false, showNotes: false };
        var used = function (prefs) { return NT.PRESETS.filter(function (name) { return NT.follows(prefs, name); }).join(); };
        var from = function (prefs, name) { return Object.assign({}, prefs, NT.start(prefs, name)); };
        same(NT.PRESETS, ["zen", "classic", "dashboard"], "the empty page is no preset");
        same(used(fresh), "classic", "a new profile");
        same(NT.start(fresh, "classic"), {}, "nothing to change");
        var zen = from(fresh, "zen");
        same([used(zen), zen.showClock, zen.showDate, zen.showLinks, zen.backgroundMode, zen.pattern], ["zen", true, true, false, "pattern", "contours"], "zen");
        var classic = from(zen, "classic");
        same([used(classic), classic.showGreeting, classic.showClock, classic.backgroundMode], ["classic", true, false, "solid"], "classic after zen");
        var all = from(zen, "dashboard");
        same([used(all), all.showNotes, all.showSummary, all.backgroundMode], ["dashboard", true, true, "solid"], "dashboard");
        ["image", "gradient"].forEach(function (mode) {
            var own = Object.assign({}, fresh, { backgroundMode: mode });
            NT.PRESETS.forEach(function (name) { same(from(own, name).backgroundMode, mode, name + " keeps it"); });
        });
        same(from(Object.assign({}, fresh, { backgroundMode: "pattern", pattern: "waves" }), "zen").pattern, "waves", "a pattern of their own too");
        same(used(Object.assign({}, zen, { showNotes: true })), "", "changed by hand: none");
        same(used(Object.assign({}, fresh, { page: "blank" })), "", "an empty page");
        same(from({ page: "blank", backgroundMode: "solid", showLinks: true }, "zen").page, "own", "back from the empty page");
    "#);
}

#[test]
fn optional_buttons_show_only_when_chosen_and_when_they_can_do_something() {
    run(r#"
        var el = function (id) { return document.getElementById(id); };
        el("tab-count").appendChild(new Element("span"));
        var optional = ["tab-count", "bookmarks-btn", "split-btn", "capture", "sidebar-toggle"];
        var hidden = function () { return optional.map(function (id) { return el(id).hidden; }); };
        function tabs(n) { return Array.from({ length: n }, function (_, i) { return { id: i + 1, title: "T", state: "sleeping" }; }); }
        show(1, "https://a.example/", { tabs: tabs(1) }); same(hidden(), [true, true, true, true, true], "none at first");
        var all = { layout: "standard", toolbarButtons: { tabCount: true, bookmarks: true, splitView: true, capture: true, sidebar: true } };
        show(1, "https://a.example/", { tabs: tabs(1), appearance: all }); same(hidden(), [false, false, false, false, false], "all of them");
        same([el("split-btn").disabled, el("capture").disabled, el("tab-count").firstChild.textContent], [true, false, "1"], "one page");
        show(2, "", { tabs: tabs(100), appearance: all });
        same([el("split-btn").disabled, el("capture").disabled, el("tab-count").firstChild.textContent], [true, true, "99+"], "a new tab, and many");
        var pages = ["", "https://a.example/", "https://b.example/"].map(function (url, i) { return { id: i + 1, title: "T", state: "background", url: url }; });
        show(1, "", { tabs: pages, appearance: all }); same(el("split-btn").disabled, true, "the New Tab page is no half of the window");
        show(2, "https://a.example/", { tabs: pages.slice(0, 2), appearance: all }); same(el("split-btn").disabled, true, "nor the other half of a page");
        show(2, "https://a.example/", { tabs: pages, appearance: all }); same([el("split-btn").disabled, el("split-btn").getAttribute("aria-pressed")], [false, "false"], "two pages");
        show(1, "https://a.example/", { tabs: tabs(1), appearance: { layout: "sidebarRight" } }); same(el("sidebar-toggle").hidden, false, "side tabs always have theirs");
        show(1, "https://a.example/", { tabs: tabs(1), zoom: 120 }); same(el("zoom").hidden, false, "another zoom level");
        show(1, "https://a.example/", { tabs: tabs(1), zoom: 120, appearance: { layout: "standard", toolbarButtons: { zoom: false } } });
        same(el("zoom").hidden, true, "nobody wants to see it");
    "#);
}

/// Three tabs in the strip, the second one asleep. `more` goes into the state.
const STRIP: &str = r#"
    var strip = document.getElementById("tabs"), A = "https://a.example/";
    function bar(active, more) {
        show(active, A, Object.assign({ tabs: [1, 2, 3, 4].map(function (id) {
            return { id: id, title: "Tab " + id, state: id === active ? "active" : id === 2 ? "sleeping" : "background" };
        }) }, more));
    }
    var went = function () { return messages("activateTab").map(function (m) { return m.id; }); };
    function notch(by) { return fire(strip, "wheel", { deltaX: 0, deltaY: by * 100, wheelDeltaY: by * -120 }); }
"#;

#[test]
fn the_wheel_goes_to_the_next_tab_only_when_chosen() {
    run(&format!(
        r#"{STRIP}
        bar(1); same([notch(1).prevented, strip.scrollLeft, went()], [true, 100, []], "it scrolls the strip");
        bar(1, {{ wheelSwitches: true }}); notch(1); wait(100); same(went(), [], "a sleeping tab waits for the wheel to rest");
        wait(100); same(went(), [2], "it rests");
        bar(2, {{ wheelSwitches: true }}); wait(400); notch(-1); wait(1); same(went(), [2, 1], "a tab that is awake shows at once");
        // Quick notches: Rust has not answered yet, and the sleeping tab on the way stays asleep.
        bar(1, {{ wheelSwitches: true }}); wait(400); notch(1); notch(1); notch(1); wait(200); same(went(), [2, 1, 4], "over the sleeping one");
        notch(1); wait(400); same(went(), [2, 1, 4], "the last tab is the end");
        bar(4, {{ wheelSwitches: true }}); wait(400);
        for (var i = 0; i < 3; i++) fire(strip, "wheel", {{ deltaX: 0, deltaY: -10, wheelDeltaY: 30 }});
        wait(200); same(went().length, 3, "small steps of a touchpad");
        fire(strip, "wheel", {{ deltaX: 0, deltaY: -10, wheelDeltaY: 30 }}); wait(200); same(went().pop(), 3, "add up");
        fire(strip, "wheel", {{ deltaX: 90, deltaY: 10, wheelDeltaY: -120 }}); wait(400); same(went().length, 4, "sideways it scrolls");
    "#
    ));
}

#[test]
fn a_double_click_on_a_tab_does_what_was_chosen() {
    run(&format!(
        r#"{STRIP}
        var asked = function () {{ return messages("tabAction").map(function (m) {{ return m.id + m.action; }}); }};
        bar(1);
        var tab = strip.children[2], inside = new Element("span"), cross = new Element("button");
        inside.closest = function (q) {{ return q === ".tab" ? tab : null; }};
        cross.closest = function (q) {{ return q === ".tab" ? tab : q === "button" ? cross : null; }};
        [inside, cross].forEach(function (el) {{ tab.appendChild(el); }});
        function twice(el) {{ fire(strip, "dblclick", {{ target: el, button: 0 }}); }}
        twice(inside); same(asked(), [], "nothing, as before");
        [["close", "close"], ["pin", "toggle-pin"], ["duplicate", "duplicate"], ["sleep", "sleep"]].forEach(function (c) {{
            bar(1, {{ doubleClick: c[0] }}); twice(inside); same(asked().pop(), "3" + c[1], c[0]);
        }});
        twice(cross); same(asked().length, 4, "two quick clicks on the ×");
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

#[test]
fn a_tooltip_that_is_showing_gets_its_new_text() {
    run(r#"
        var pill = document.getElementById("sleep-indicator"), reload = document.getElementById("reload");
        var layer = document.getElementById("tip-layer"), looks = [], at = 0;
        Object.defineProperty(layer, "scrollTop", { get: function () { return at; }, set: function (y) { at = y; looks.push(y); } });
        function bar(count, loading) {
            show(1, "https://a.example/", { sleepingCount: count, memorySaver: true, loading: loading,
                appearance: { layout: "standard", showMemoryIndicator: true } });
        }
        bar(0);
        var none = pill.title; same([none !== "", looks], [true, []], "the pointer is somewhere else");
        document.hovered = pill;
        bar(0); same(looks, [], "the same text");
        bar(1); same([pill.title !== none, looks], [true, [1]], "the engine looks again, once");
        bar(1, true); same(looks, [1], "not for the label of something else");
        bar(2, true); same(looks, [1, 0], "the layer goes back and forth");
        document.hovered = reload; bar(2, false); same(looks, [1, 0], "a click on a button hides its tooltip for good");

        // Under an open panel the label only waits.
        document.hovered = pill; mb.quietTips(true); bar(1);
        same([pill.title, pill.dataset.tip !== none, looks.length], ["", true, 2], "no tooltip above a panel");
        bar(2); mb.quietTips(false); same([pill.title, looks.length], [none, 2], "it is back");
    "#);
}

/// Asked for in issue #35: what had no room on the bar was cut off, and nothing said that it was there.
#[test]
fn the_bookmarks_bar_has_folders_and_a_menu_with_what_does_not_fit() {
    run(r#"
        var bar = document.getElementById("bookmarks-bar"), room = 450;
        window.getComputedStyle = function () { return { colorScheme: "dark", paddingRight: "10px", getPropertyValue: function () { return ""; } }; };
        Object.defineProperty(Element.prototype, "clientWidth", { get: function () { return room; } });
        Object.defineProperty(Element.prototype, "offsetWidth", { get: function () { return /bm-more/.test(this.className) ? 28 : 100; } });
        Object.defineProperty(Element.prototype, "offsetLeft", { get: function () { return 100 * this.parentNode.children.indexOf(this); } });
        Element.prototype.closest = function (q) {
            var names = this.className.split(" ");
            return names.indexOf("bm") >= 0 && (q === ".bm" || (q === ".bm:not(.bm-more)" && names.length === 1)) ? this : null;
        };
        function page(name, title) { return { title: title === undefined ? name : title, url: "https://" + name + ".test/" }; }
        function show5(more) {
            show(1, "https://a.example/", {
                appearance: { layout: "standard", bookmarksBarMode: "always" }, bookmarksMore: more,
                bookmarksBar: [{ title: "Work", folder: 7 }, page("a"), page("b", ""), page("c"), page("d")],
            });
            return bar.children.filter(function (b) { return !b.hidden; }).map(function (b) { return b.dataset.url || b.dataset.folder || "+" + b.dataset.from; });
        }
        same(show5(false), ["7", "https://a.test/", "https://b.test/", "https://c.test/", "+4"], "the fifth is in the menu");
        same(/b\.test/.test(bar.children[2].attrs["aria-label"]), true, "without a name there is a picture, and a name for who can't see it");
        same(bar.children[2].querySelectorAll(".bm-name").length, 0, "no text");
        fire(bar, "click", { target: bar.children[0] });
        fire(bar, "click", { target: bar.children[5] });
        same(messages("bookmarksMenu").map(function (m) { return [m.folder, m.from]; }), [[7, 0], [null, 4]], "both open a menu");
        fire(bar, "click", { target: bar.children[1], button: 0 });
        same(messages("navigate").map(function (m) { return m.input; }), ["https://a.test/"], "a bookmark opens its page");

        function drag(from, to, x) {
            fire(bar, "dragstart", { target: bar.children[from] });
            fire(bar, "dragover", { target: bar.children[to], clientX: x });
            fire(bar, "drop", { target: bar.children[to] });
            fire(bar, "dragend", { target: bar.children[from] });
        }
        drag(3, 1, 20); drag(1, 3, 80); drag(3, 0, 80); drag(1, 1, 80); drag(1, 5, 5);
        same(messages("placeBookmark").map(function (m) { return [m.url, m.nextTo, m.after]; }),
            [["https://c.test/", "https://a.test/", false], ["https://a.test/", "https://c.test/", true]], "next to the other one");
        same(messages("moveBookmarkToFolder").map(function (m) { return [m.url, m.folderId]; }), [["https://c.test/", 7]], "into the folder");

        room = 520;
        same(show5(true).pop(), "+4", "there is more than the bar was told of");
        same(show5(false).length, 5, "all fit, and the last button is gone");
    "#);
}

/// Asked for in issue #14: only Remove in the popover or in a menu removes a bookmark.
#[test]
fn the_star_of_a_saved_page_edits_the_bookmark_and_never_removes_it() {
    run(r#"
        var star = document.getElementById("star");
        function bar(saved) { show(1, "https://a.example/", { bookmarkable: true, bookmarked: saved }); }
        bar(false); var add = star.title;
        bar(true); same([star.title !== add, star.title], [true, MB.t("chrome.editBookmark")], "the label says what it does");
        sent.length = 0;
        fire(star, "click"); fire(star, "click");
        mb.openPanel("bookmark"); mb.openPanel("bookmark"); // Ctrl+D
        same(messages("openPanel").map(function (m) { return m.panel; }), ["bookmark", "bookmark", "bookmark", "bookmark"], "the popover");
        same(sent.length, 4, "and nothing else");
    "#);
}

#[test]
fn a_panel_is_prepared_when_the_pointer_rests_on_its_button() {
    run(r#"
        var button = document.getElementById("downloads");
        var asked = function () { return messages("prepareOverlay").length; };
        function bar(panel) {
            show(1, "https://a.example/", { activePanel: panel, downloads: { visible: true, active: 0, progress: null } });
        }
        bar(null);
        fire(button, "mouseenter"); wait(20); fire(button, "mouseleave"); wait(200);
        same(asked(), 0, "the pointer only passed");
        fire(button, "mouseenter"); wait(60); same(asked(), 1, "it rests");
        wait(500); same(asked(), 1, "once");
        fire(button, "mouseleave");
        bar("downloads"); fire(button, "mouseenter"); wait(60); same(asked(), 1, "a panel is open already");
        bar(null); fire(ADDRESS, "mousedown"); same(asked(), 2, "suggestions are next");
    "#);
}

#[test]
fn an_answer_that_is_late_never_takes_back_a_newer_change() {
    run(r#"
        var saver = MB.saver();
        same(saver.knowsAll({}), true, "nothing was changed yet");
        saver.send({ a: 1 }); saver.send({ a: 1, b: 1 });
        same(messages("saveConfig").map(function (m) { return m.edit; }), [1, 2], "each change has its number");
        same(saver.knowsAll({ edit: 1 }), false, "the answer to the first change");
        same(saver.knowsAll({}), false, "news from somewhere else, still without the second one");
        same(saver.knowsAll({ edit: 2 }), true, "the answer to the last one");
        same(saver.knowsAll({}), true, "from now on every state is newer");
    "#);
}

/// The preferences of the New Tab page, all of them, as Rust sends them.
fn new_tab_prefs(change: impl FnOnce(&mut gunwale::config::NewTabPrefs)) -> String {
    let mut prefs = gunwale::config::NewTabPrefs::default();
    change(&mut prefs);
    serde_json::to_string(&prefs).expect("it is plain data")
}

#[test]
fn the_new_tab_page_gives_back_every_preference_when_one_changes() {
    let prefs = new_tab_prefs(|p| {
        p.show_notes = true;
        p.links_columns = 5;
        p.custom_url = "https://a.example/".into();
        p.image_blur = 12;
    });
    run(&format!(
        r##"
        var prefs = {prefs};
        show(1, "", {{ newTab: {{ quickLinks: [], prefs: prefs, notes: "milk", engines: [] }} }});
        var notes = document.getElementById("ntp-inner").children.slice(-1)[0];
        same(notes.className, "ntp-notes", "the notes are there");
        fire(notes.querySelector("#ntp-notes-toggle"), "click");
        var saved = messages("saveNewTabPrefs")[0].prefs;
        var changed = Object.keys(Object.assign({{}}, prefs, saved)).filter(function (key) {{ return saved[key] !== prefs[key]; }});
        same([changed, saved.notesCollapsed], [["notesCollapsed"], true], "only that one is different");
        "##
    ));
}

#[test]
fn a_note_follows_what_another_window_writes_and_never_goes_back() {
    let prefs = new_tab_prefs(|p| p.show_notes = true);
    run(&format!(
        r##"
        function given(notes, edit) {{
            show(1, "", {{ newTab: {{ quickLinks: [], prefs: {prefs}, notes: notes, notesEdit: edit, engines: [] }} }});
        }}
        function saved() {{ var all = messages("saveNotes"), last = all[all.length - 1]; return [all.length, last.text, last.known, last.edit]; }}
        given("milk", 0);
        var field = document.getElementById("ntp-inner").children.slice(-1)[0].querySelector("#ntp-notes");
        field.focus();
        // Written in another window: this one shows it, also while it has the keyboard.
        given("milk\neggs", 0);
        same([field.value, field.selectionStart], ["milk\neggs", 9], "the new text, and the cursor at its end");
        type("\nbread"); wait(400);
        same(saved(), [1, "milk\neggs\nbread", "milk\neggs", 1], "nothing of it is written over");
        // What Rust sent before it had that.
        given("milk\neggs", 0);
        same(field.value, "milk\neggs\nbread", "an older text doesn't come back");
        // The other window writes while this one does: what is typed here stays until Rust has joined them.
        type("\ntea");
        given("milk\neggs\nbread\nsalt", 1);
        same(field.value, "milk\neggs\nbread\ntea", "nobody takes away what is being typed");
        wait(400);
        same(saved(), [2, "milk\neggs\nbread\ntea", "milk\neggs\nbread", 2], "Rust hears which text it was written over");
        given("milk\neggs\nbread\ntea\nsalt", 2);
        same(field.value, "milk\neggs\nbread\ntea\nsalt", "both are there");
        "##
    ));
}

#[test]
fn the_clock_ticks_only_while_the_page_is_on_screen() {
    let prefs = new_tab_prefs(|p| {
        p.show_clock = true;
        p.clock_seconds = true;
    });
    run(&format!(
        r#"
        var page = {{ newTab: {{ quickLinks: [], prefs: {prefs}, notes: "", engines: [] }} }};
        var clock = document.getElementById("ntp-clock"), writes = 0, text = "";
        Object.defineProperty(clock, "textContent", {{ get: function () {{ return text; }}, set: function (t) {{ text = t; writes++; }} }});
        var waiting = function () {{ return timers.filter(function (t) {{ return t.fn; }}).length; }};
        show(1, "https://a.example/"); wait(5000); var others = waiting();
        show(2, "", page); wait(5000); same([/^\d\d:\d\d:\d\d$/.test(text), waiting()], [true, others + 1], "one timer");
        document.hidden = true; fire(document, "visibilitychange"); same(waiting(), others, "none while the window is hidden");
        document.hidden = false; fire(document, "visibilitychange"); same(waiting(), others + 1, "it goes on");
        show(1, "https://a.example/"); wait(5000); same(waiting(), others, "none behind a site");
        "#
    ));
}

#[test]
fn a_quick_link_keeps_its_colour_when_the_links_are_saved() {
    let prefs = new_tab_prefs(|_| {});
    run(&format!(
        r##"
        var links = [
            {{ title: "Mail", url: "https://mail.example/", color: "#10a5a4" }},
            {{ title: "Maps", url: "https://maps.example/", favicon: "/favicon/1" }},
            {{ title: "News", url: "https://news.example/" }},
        ];
        show(1, "", {{ newTab: {{ quickLinks: links, prefs: {prefs}, notes: "", engines: [] }} }});
        var tiles = document.getElementById("links").children;
        same(tiles.length, 3, "one tile each, and none to add another");
        fire(tiles[0], "dragstart"); fire(tiles[2], "drop");
        same(messages("saveQuickLinks")[0].links, [
            {{ title: "Maps", url: "https://maps.example/", color: null }},
            {{ title: "News", url: "https://news.example/", color: null }},
            {{ title: "Mail", url: "https://mail.example/", color: "#10a5a4" }},
        ], "sorted, with the colour and without the picture");
        "##
    ));
}

#[test]
fn the_form_of_a_quick_link_stays_with_its_link() {
    let prefs = new_tab_prefs(|_| {});
    run(&format!(
        r##"
        function given(list) {{ show(1, "", {{ newTab: {{ quickLinks: list, prefs: {prefs}, notes: "", engines: [] }} }}); }}
        function link(title) {{ return {{ title: title, url: "https://" + title.toLowerCase() + ".example/" }}; }}
        function titles(message) {{ return message.links.map(function (l) {{ return l.title; }}).join(); }}
        var links = document.getElementById("links");
        given([link("Mail"), link("Maps")]);
        fire(document.getElementById("edit-links"), "click");
        fire(links.children[1], "click");
        var form = document.getElementById("link-form"), title = form.querySelector("#link-title");
        same([form.hidden, title.value], [false, "Maps"], "the form of the second link");

        given([link("News"), link("Mail"), link("Maps")]);
        title.value = "Atlas";
        fire(form, "submit");
        same(titles(messages("saveQuickLinks")[0]), "News,Mail,Atlas", "another window put one in front");

        fire(links.children[0], "click"); fire(links.children[0], "dragstart"); fire(links.children[2], "drop");
        title.value = "Today";
        fire(form, "submit");
        same(titles(messages("saveQuickLinks")[2]), "Mail,Atlas,Today", "it was dragged to the end");

        fire(links.children[0], "click");
        given([link("Atlas")]);
        same(form.hidden, true, "its link is gone");
        "##
    ));
}

#[test]
fn a_double_click_removes_one_quick_link() {
    let prefs = new_tab_prefs(|_| {});
    run(&format!(
        r##"
        var list = ["a", "b", "c"].map(function (name) {{ return {{ title: name, url: "https://" + name + ".example/" }}; }});
        show(1, "", {{ newTab: {{ quickLinks: list, prefs: {prefs}, notes: "", engines: [] }} }});
        fire(document.getElementById("edit-links"), "click");
        function remove() {{ return document.getElementById("links").children[0].children[2]; }}
        fire(remove(), "click", {{ detail: 1 }}); fire(remove(), "click", {{ detail: 2 }});
        same(messages("saveQuickLinks").length, 1, "the second click came to the next link");
        fire(remove(), "click", {{ detail: 0 }});
        same(messages("saveQuickLinks")[1].links.length, 1, "the keyboard has no clicks to count");
        "##
    ));
}

#[test]
fn numbers_follow_the_forms_of_each_language() {
    run(r#"
        function texts(language) {
            MB.setLocale({ tabs: { thingOne: "{count} thing", thingOther: "{count} things" } }, { language: language });
            return [0, 1, 2].map(function (n) { return MB.plural("tabs.thing", n); }).concat(MB.percent(33.4));
        }
        same(texts("en"), ["0 things", "1 thing", "2 things", "33%"], "English");
        same(texts("pt-BR"), ["0 things", "1 thing", "2 things", "33%"], "Portuguese");
        same(texts("fr"), ["0 thing", "1 thing", "2 things", "33\u00a0%"], "French has one form for 0 and 1");
        same(texts("ru"), ["0 things", "1 thing", "2 things", "33\u00a0%"], "Russian");
        same(texts("tr"), ["0 things", "1 thing", "2 things", "%33"], "Turkish writes the sign first");
        same(texts("hi"), ["0 thing", "1 thing", "2 things", "33%"], "Hindi has one form for 0 and 1");
    "#);
}

/// The pinned ones come before the button of all of them, in their order, and stay the same elements
/// while the rest of the bar changes: a click needs its button until the pointer is up.
#[test]
fn pinned_extensions_have_their_own_buttons() {
    run(r#"
        function names() {
            return row.children.filter(function (b) { return b.dataset.id; }).map(function (b) { return b.dataset.id; });
        }
        function withExtensions(ext, more) { show(1, "https://a.example/", Object.assign({ extensions: ext }, more)); }
        var row = document.getElementById("rail-right"), all = document.getElementById("extensions");
        var add = document.getElementById("add-extension");
        row.appendChild(all);
        withExtensions(null);
        same([all.hidden, add.hidden, names().length], [true, true, 0], "nothing without extensions");
        withExtensions({ any: false, canAdd: true, pinned: [] });
        same([all.hidden, add.hidden], [true, false], "the store page of one");
        fire(add, "click");
        same(messages("extension")[0].act, "get", "it is asked for");

        var two = [{ id: "a", name: "A", icon: "data:," }, { id: "b", name: "B", icon: "data:," }];
        withExtensions({ any: true, pinned: two, open: null });
        same([all.hidden, names(), row.children.indexOf(all)], [false, ["a", "b"], 2], "in their order");
        var first = row.children[0];
        withExtensions({ any: true, pinned: two, open: "a", asks: true }, { loading: true });
        same([row.children[0] === first, first.classList.contains("panel-open"), all.classList.contains("asks")], [true, true, true], "marked");
        fire(first, "click");
        same([messages("extension")[1].act, messages("extension")[1].id], ["use", "a"], "its own button");
        withExtensions({ any: true, pinned: [], open: null });
        same(names(), [], "unpinned");
    "#);
}

/// The buttons beside the address bar have a limit on each side, and less room in a narrow window. The rest
/// is in a menu, but never a button that the person hid.
#[test]
fn buttons_without_room_go_into_a_menu_and_hidden_ones_do_not() {
    run(r#"
        var width = 1280, right = document.getElementById("rail-right"), left = document.getElementById("rail-left");
        var row = document.getElementById("tool-row"), more = document.getElementById("more"), set = {};
        window.getComputedStyle = function () { return { colorScheme: "dark", columnGap: "4px", paddingLeft: "0px", getPropertyValue: function () { return ""; } }; };
        Object.defineProperty(Element.prototype, "clientWidth", { get: function () { return width; } });
        Object.defineProperty(Element.prototype, "offsetWidth", { get: function () { return 32; } });
        row.style.setProperty = function (name, value) { set[name] = parseFloat(value); };
        ["sidebar-toggle", "back", "forward", "reload", "home"].forEach(function (id) { left.appendChild(document.getElementById(id)); });
        ["tab-search", "extensions", "downloads", "new-private", "stats-btn", "more", "settings"].forEach(function (id) { right.appendChild(document.getElementById(id)); });
        function bar(pinned, more) {
            var list = [];
            for (var i = 0; i < pinned; i++) list.push({ id: "e" + i, name: "E" + i, icon: "data:," });
            show(1, "https://a.example/", {
                appearance: { layout: "standard", toolbarButtons: { stats: false } },
                extensions: { any: pinned > 0, pinned: list }, loading: !!more,
                downloads: { visible: false, active: more ? 1 : 0, progress: null },
            });
        }
        function seen(side) {
            return side.children.filter(function (b) { return !b.hidden && !b.classList.contains("in-more"); }).length;
        }
        function menu() {
            sent.length = 0;
            fire(more, "click");
            return messages("toolbarContextMenu")[0].more.map(function (m) { return m.extension || m.button; });
        }

        bar(3);
        same([more.hidden, set["--rail"]], [true, 36 * seen(right)], "all fit, and both sides are as wide as the fuller one");
        bar(15);
        same([more.hidden, seen(right)], [false, 10], "at most ten on a side");
        same(menu().length + seen(right) - 2, 15 + 4, "and nothing got lost");
        same(menu().slice(0, 1).concat(menu().indexOf("stats")), ["e4", -1], "the last ones went first; the hidden button isn't there");

        // Narrow: fewer buttons before the address bar gets too small, and a running download stays.
        bar(15, true); width = 700; resized();
        same([seen(right) < 10, menu().indexOf("downloads"), 700 - 2 * set["--rail"] >= 196], [true, -1, true], "room for the address");
        width = 1280; bar(0); resized();
        same([more.hidden, seen(right)], [true, 4], "all of them are back");
    "#);
}

/// A folder with nothing but folders in it said "0" and "empty", with all its bookmarks further down.
#[test]
fn a_folder_of_the_bookmarks_page_shows_what_is_in_the_folders_inside_it() {
    let page = r#"
        Element.prototype.cloneNode = function () { return new Element(this.tagName); };
        Object.defineProperty(Element.prototype, "content", { get: function () { return this; } });
        window.Option = function (text) { var o = new Element("option"); o.textContent = text; return o; };
    "#;
    let scenario = r#"
        mbReceive({ type: "bookmarks",
            folders: [{ id: 1, name: "Trips", position: 1 }, { id: 2, name: "Japan", parentId: 1, position: 1 },
                { id: 3, name: "Kyoto", parentId: 2, position: 1 }, { id: 4, name: "Empty", position: 2 }],
            items: [{ url: "https://a.example/", title: "A", folderId: 3 }, { url: "https://b.example/", title: "B", folderId: 3 },
                { url: "https://c.example/", title: "C", folderId: 1 }] });
        var texts = function (id, name) {
            return document.getElementById(id).querySelectorAll("." + name).map(function (e) { return e.textContent; }).join();
        };
        var open = function (at) { fire(document.getElementById("folder-list").querySelectorAll(".folder-btn")[at], "click"); };
        same(texts("folder-list", "folder-count"), "3,0,3,2,2,0", "all, no folder, Trips, Japan, Kyoto, Empty");
        open(2);
        same(texts("list", "row-title"), "Japan,C", "the folder inside comes first");
        fire(document.getElementById("list").querySelectorAll(".folder-inside")[0], "click");
        same(texts("list", "row-title"), "Kyoto", "and opens");
        same(document.getElementById("empty").hidden, true, "a folder with a folder is not empty");
        open(5);
        same(document.getElementById("empty").hidden, false, "this one is");
    "#;
    run_all(&[
        ("fields", "var FIELDS = {}, location = { hash: \"\" };"),
        ("dom.js", include_str!("top_bar/dom.js")),
        ("page", page),
        ("common.js", include_str!("../ui/shared/common.js")),
        ("lists.js", include_str!("../ui/pages/lists.js")),
        ("bookmarks.js", include_str!("../ui/pages/bookmarks.js")),
        ("scenario", scenario),
    ]);
}

/// #59: Chromium scrolls with the pointer from this press on when the list is long, and then no click comes.
#[test]
fn the_middle_button_closes_a_tab_and_never_scrolls_the_list() {
    run(r#"
        ["standard", "sidebarLeft"].forEach(function (layout) {
            show(1, "https://a.example/", {
                appearance: { layout: layout },
                tabs: [{ id: 1, url: "https://a.example/", title: "A" }, { id: 2, url: "https://b.example/", title: "B" }],
            });
            var tabs = document.getElementById("tabs"), tab = new Element("div");
            tab.dataset.id = "2";
            tab.closest = function (q) { return q === ".tab" ? tab : null; };
            var held = [0, 1].map(function (button) { return fire(tabs, "mousedown", { target: tab, button: button }).prevented; });
            same(held, [false, true], layout);
            sent.length = 0;
            fire(tabs, "auxclick", { target: tab, button: 1 });
            same(messages("closeTab").map(function (m) { return m.id; }), [2], layout);
        });
    "#);
}

#[test]
fn the_shield_says_whether_one_site_or_every_site_is_left_alone() {
    run(r#"
        var shield = document.getElementById("shield");
        var look = function () {
            return [shield.classList.contains("paused"), shield.classList.contains("off"), shield.getAttribute("aria-label")];
        };
        function on(site, more) { show(1, site, { shield: Object.assign({ active: true, off: false, blocked: 0 }, more) }); }
        on("https://a.example/", { active: false });
        same(look(), [true, false, "chrome.blockerPaused"], "paused on this site");
        on("https://b.example/", { active: false, off: true });
        same(look(), [true, true, "chrome.blockerOff"], "off for every site");
        on("https://b.example/", {});
        same([look()[0], look()[1]], [false, false], "on again");
    "#);
}

/// The switch to darken websites is only for who asks for it, shows the state of the one choice there
/// is, and does nothing by itself.
#[test]
fn the_switch_of_dark_sites_shows_the_choice_and_sends_it() {
    run(r#"
        var button = document.getElementById("dark-sites");
        var bar = function (shown, dark) {
            show(1, "https://a.example/", { appearance: { layout: "standard", toolbarButtons: { darkSites: shown } }, darkSites: dark });
        };
        bar(false, false);
        same(button.hidden, true, "not on the bar unless it was asked for");
        bar(true, false);
        same([button.hidden, button.getAttribute("aria-pressed"), button.classList.contains("on")], [false, "false", false], "off");
        bar(true, true);
        same([button.getAttribute("aria-pressed"), button.classList.contains("on")], ["true", true], "on");
        sent.length = 0;
        fire(button, "click");
        same(messages("toggleDarkSites").length, 1, "one click, one message");
        sent.length = 0;
        wait(600000);
        same(messages("toggleDarkSites").length, 0, "nothing repeats it later");
    "#);
}

/// A strip with sizes. `parts`: "t1" a tab, "p1" a pinned one, "g10" the name of a group, and
/// "t2:10" a tab of that group. Tabs are 200 long, pinned ones 40, names 60, with 2 between them.
const SIZED: &str = r#"
    var TABS = document.getElementById("tabs"), VERTICAL = false, parts = {};
    function lay(spec, layout, more) {
        VERTICAL = !!layout && layout !== "standard";
        var tabs = [], groups = [];
        spec.split(" ").forEach(function (p) {
            var id = Number(p.slice(1).split(":")[0]), group = p.split(":")[1];
            if (p[0] === "g") groups.push({ id: id, name: "g", color: "blue", collapsed: false });
            else tabs.push({ id: id, url: "https://" + id + ".example/", title: p, pinned: p[0] === "p", groupId: group ? Number(group) : null });
        });
        (more && more.collapsed || []).forEach(function (id) { groups.forEach(function (g) { if (g.id === id) g.collapsed = true; }); });
        mb.update({ tabs: tabs, activeId: more && more.active || tabs[0].id, url: tabs[0].url, security: "none", newTab: null,
            appearance: Object.assign({ layout: layout || "standard" }, more && more.appearance), groups: groups,
            pinnedTabGroups: [], bookmarksBar: [] });
        var at = 4;
        parts = {};
        var names = spec.split(" "), t = 0, g = 0;
        TABS.children.forEach(function (node) {
            if (node.id === "tab-drop-line") return;
            var name = names[t++];
            var size = node.hidden ? 0 : name[0] === "g" ? 60 : name[0] === "p" ? 40 : 200;
            var start = at;
            if (!node.hidden) at += size + 2;
            node.isConnected = true;
            node.closest = function (q) { return q === (name[0] === "g" ? ".tab-group-chip" : ".tab") ? node : null; };
            var along = [VERTICAL ? "offsetTop" : "offsetLeft", VERTICAL ? "offsetHeight" : "offsetWidth"];
            var across = [VERTICAL ? "offsetLeft" : "offsetTop", VERTICAL ? "offsetWidth" : "offsetHeight"];
            node[along[0]] = start; node[along[1]] = size; node[across[0]] = 4; node[across[1]] = 30;
            node.getBoundingClientRect = function () {
                var r = VERTICAL ? { left: 4, top: start, width: 30, height: size } : { left: start, top: 4, width: size, height: 30 };
                r.right = r.left + r.width; r.bottom = r.top + r.height;
                return r;
            };
            parts[name.split(":")[0]] = node;
        });
        TABS.getBoundingClientRect = function () {
            return VERTICAL ? { left: 0, top: 0, right: 240, bottom: 800 } : { left: 0, top: 0, right: 1280, bottom: 38 };
        };
        document.getElementById("sidebar").getBoundingClientRect = TABS.getBoundingClientRect;
        sent.length = 0;
    }
    function point(along, across) {
        across = across === undefined ? 20 : across;
        return { button: 0, buttons: 1, detail: 1, clientX: VERTICAL ? across : along, clientY: VERTICAL ? along : across };
    }
    // Take the tab in its middle, or `at` this far from its start.
    var taken = 0;
    function take(name, at) {
        var node = parts[name];
        taken = (VERTICAL ? node.offsetTop : node.offsetLeft) + (at === undefined ? (VERTICAL ? node.offsetHeight : node.offsetWidth) / 2 : at);
        fire(TABS, "mousedown", Object.assign({ target: node }, point(taken)));
    }
    function drag(by, across) { fire(window, "mousemove", point(taken + by, across)); }
    function drop(by, across) { drag(by, across); fire(window, "mouseup", point(taken + by, across)); }
    function moved(name) { var m = /\((-?\d+)px\)/.exec(parts[name].style.transform || ""); return m ? Number(m[1]) : 0; }
    function all() { return Object.keys(parts).map(moved); }
    function moves() { return sent.filter(function (m) { return /^moveTab/.test(m.cmd); }); }
"#;

fn sized(scenario: &str) {
    run(&format!("{SIZED}\n{scenario}"));
}

#[test]
fn the_others_make_room_exactly_where_a_dragged_tab_would_land() {
    for layout in ["standard", "sidebarLeft", "sidebarRight"] {
        sized(&format!(
            r#"
            var L = "{layout}";
            lay("t1 t2 t3", L); take("t1"); drag(90);
            same(all(), [90, 0, 0], "not yet half of the next one");
            drag(110);
            same(all(), [110, -202, 0], "the next one steps into the place that was left");
            drop(110);
            same(moves(), [{{ cmd: "moveTab", id: 1, index: 1 }}], "and it lands in the gap");

            lay("t1 t2 t3", L); take("t3"); drag(-110);
            same(all(), [0, 202, -110], "backwards the same");
            drop(-450);
            same(moves(), [{{ cmd: "moveTab", id: 3, index: 0 }}], "far past the start is the start");
            same(all(), [0, 0, 0], "nothing stays moved aside");

            lay("t1 t2 t3", L); take("t1"); drag(700);
            same(moved("t1"), 404, "it stays in the strip");
            drop(700);
            same(moves(), [{{ cmd: "moveTab", id: 1, index: 2 }}], "the end");

            lay("t1 t2 t3", L); take("t2"); drag(60); drop(20);
            same(moves(), [], "let go near its own place, it stays");
            "#
        ));
    }
}

#[test]
fn a_tab_begins_to_move_in_any_direction_and_escape_puts_all_back() {
    sized(r#"
        lay("t1 t2 t3"); take("t1");
        drag(2, 22);
        same(parts.t1.classList.contains("dragging"), false, "a shaky click");
        drag(1, 27);
        same(parts.t1.classList.contains("dragging"), true, "down counts as well as along");
        drag(300);
        same(all().slice(1), [-202, 0], "half over the next is enough");
        fire(document, "keydown", { key: "Escape" });
        same([all(), parts.t1.classList.contains("dragging"), moves()], [[0, 0, 0], false, []], "as before");
    "#);
}

#[test]
fn the_gap_never_overlaps_another_tab_wherever_the_pointer_is() {
    sized(r#"
        ["p1 p2 g10 t3:10 t4:10 t5 t6", "t1 t2 t3", "t1 g10 t2:10 t3:10 t4"].forEach(function (spec) {
            lay(spec);
            Object.keys(parts).filter(function (name) { return name[0] !== "g"; }).forEach(function (held) {
                for (var by = -600; by <= 1200; by += 17) {
                    lay(spec); take(held); drag(by > 0 && by < 6 ? 6 : by);
                    if (!parts[held].classList.contains("dragging")) continue;
                    var others = Object.keys(parts).filter(function (n) { return n !== held; }).map(function (n) {
                        return [parts[n].offsetLeft + moved(n), parts[n].offsetLeft + moved(n) + parts[n].offsetWidth];
                    }).sort(function (a, b) { return a[0] - b[0]; });
                    var free = [], end = 4;
                    others.forEach(function (r) {
                        if (r[0] - end < -1) throw new Error(spec + " " + held + " " + by + ": two on one place");
                        if (r[0] - end > 10) free.push(r[0] - end);
                        end = r[1];
                    });
                    if (free.length > 1 || (free.length && Math.abs(free[0] - parts[held].offsetWidth) > 8))
                        throw new Error(spec + " " + held + " " + by + ": gaps " + free);
                    // Pinned tabs stay before the others.
                    if (held[0] === "t" && parts.p2 && parts[held].offsetLeft + moved(held) < 0) throw new Error("out of the strip");
                    drop(by > 0 && by < 6 ? 6 : by);
                    moves().forEach(function (m) {
                        var pinned = spec.indexOf("p2") >= 0 ? 2 : 0;
                        if (m.index !== null && (held[0] === "p") !== (m.index < pinned)) throw new Error(held + " to " + m.index);
                    });
                }
            });
        });
    "#);
}

#[test]
fn groups_are_joined_and_left_where_the_gap_shows_it() {
    sized(r#"
        var spec = "t1 g10 t2:10 t3:10 t4";
        // Places: t1 4, name 206, t2 268, t3 470, t4 672. With the group closed, t4 is at 268.
        lay(spec); take("t1"); drag(132);
        same([parts.g10.classList.contains("drop-target"), moved("g10")], [true, 0], "on the name: into the group");
        drop(132);
        same(moves(), [{ cmd: "moveTabToGroup", id: 1, groupId: 10, index: null }]);
        lay(spec); take("t1"); drop(290);
        same(moves(), [{ cmd: "moveTabToGroup", id: 1, groupId: 10, index: 1 }], "past a tab of the group: inside it");

        lay(spec); take("t3"); drop(40);
        same(moves(), [], "the last of a group, moved a little, stays in it");
        lay(spec); take("t3"); drop(70);
        same(moves(), [{ cmd: "moveTabToGroup", id: 3, groupId: null, index: 2 }], "pushed past its place, it leaves");

        lay(spec, "standard", { collapsed: [10] }); take("t4"); drag(-100);
        same(parts.g10.classList.contains("drop-target"), false, "beside a closed group");
        drop(-132);
        same(moves(), [{ cmd: "moveTabToGroup", id: 4, groupId: 10, index: null }], "on its name");
        lay(spec, "standard", { collapsed: [10] }); take("t4"); drop(-160);
        same(moves(), [{ cmd: "moveTab", id: 4, index: 1 }], "past its name: before it, tabs that it hides counted");
    "#);
}

/// Places: t1 4, name 206, t2 268, t3 470, t4 672, name 874, t5 936 to 1136. The group 10 is 464 long.
#[test]
fn a_group_is_dragged_by_its_name_with_all_its_tabs() {
    for layout in ["standard", "sidebarLeft", "sidebarRight"] {
        sized(&format!(
            r#"
            var L = "{layout}", spec = "t1 g10 t2:10 t3:10 t4 g20 t5:20";
            function at(more) {{ lay(spec, L, more); take("g10"); }}
            function to(index) {{ return [{{ cmd: "moveTabGroup", id: 10, index: index }}]; }}
            at(); drag(90);
            same(all(), [0, 90, 90, 90, 0, 0, 0], "not yet half of the next one");
            drag(110);
            same(all(), [0, 110, 110, 110, -466, 0, 0], "the next one steps into the place that was left");
            drop(110);
            same([moves(), all()], [to(2), [0, 0, 0, 0, 0, 0, 0]], "and the group lands behind it");
            var order = TABS.children.filter(function (el) {{ return el.id !== "tab-drop-line"; }});
            order = ["t1", "t4", "g10", "t2", "t3", "g20", "t5"].map(function (n) {{ return order.indexOf(parts[n]); }});
            same(order, [0, 1, 2, 3, 4, 5, 6], "the strip shows it at once");

            at(); drag(330);
            same(all().slice(4), [-466, 0, 0], "another group makes room as one piece");
            drag(340);
            same(all().slice(4), [-466, -466, -466], "all of it, past its middle");
            drop(340);
            same(moves(), to(3), "never inside of it");
            at({{ collapsed: [20] }}); drop(500);
            same(moves(), to(3), "the tabs that a closed group hides count");
            at({{ collapsed: [10] }}); drop(500);
            same(moves(), to(3), "a closed group is dragged as well");
            at(); drop(-200);
            same(moves(), to(0), "the start");
            lay("p1 t2 g10 t3:10", L); take("g10"); drop(-250);
            same(moves(), to(1), "after the pinned tabs");

            // Wherever it is held, the gap is as long as the group and no two are on one place.
            var side = VERTICAL ? "offsetTop" : "offsetLeft", size = VERTICAL ? "offsetHeight" : "offsetWidth";
            for (var by = -220; by <= 520; by += 13) {{
                at(); drag(by);
                var end = 4, free = [];
                ["t1", "t4", "g20", "t5"].map(function (n) {{
                    return [parts[n][side] + moved(n), parts[n][size]];
                }}).sort(function (a, b) {{ return a[0] - b[0]; }}).forEach(function (r) {{
                    if (r[0] < end) throw new Error(by + ": two on one place");
                    if (r[0] - end > 10) free.push(r[0] - end);
                    end = r[0] + r[1];
                }});
                var wrong = free.length > 1 || free.length && Math.abs(free[0] - 464) > 8;
                if (wrong) throw new Error(by + ": gaps " + free);
                same(moved("t2"), moved("g10"), "the tabs go with the name");
            }}
            "#
        ));
    }
}

#[test]
fn a_click_on_the_name_of_a_group_folds_it_and_a_drag_does_not() {
    sized(r#"
        var spec = "t1 g10 t2:10 t3:10 t4";
        // The engine sends the click right after the button is let go.
        function letGo(by, across) { drop(by, across); fire(TABS, "click", { target: parts.g10 }); wait(500); }
        function folds() { return messages("toggleTabGroup").length; }
        function looks(name) {
            return ["g10", "t2", "t3", "t4"].map(function (p) { return parts[p].classList.contains(name); });
        }
        lay(spec); take("g10"); letGo(3);
        same([moves(), folds()], [[], 1], "a click");
        lay(spec); take("g10"); letGo(40);
        same([moves(), folds()], [[], 0], "let go near its own place");
        lay(spec); take("g10"); letGo(110);
        same([moves().length, folds()], [1, 0], "dragged");

        lay(spec); take("g10"); drag(110);
        same(looks("group-moving"), [true, true, true, false], "the tabs of the group and no other");
        fire(document, "keydown", { key: "Escape" });
        same([all(), looks("group-moving")], [[0, 0, 0, 0, 0], [false, false, false, false]], "Escape puts all back");
        letGo(110);
        same([moves(), folds()], [[], 0], "and nothing was changed");

        lay(spec, "standard", { appearance: { allowDragSplit: true } }); take("g10"); drag(110); drag(110, 300);
        var root = document.documentElement.classList;
        same([all(), looks("leaving")], [[0, 0, 0, 0, 0], [true, true, true, false]], "outside");
        same(root.contains("tab-refused"), true, "the pointer says so");
        letGo(110, 300);
        same([moves(), folds(), messages("tabDrag")], [[], 0, []], "a group never leaves its window");
        same([looks("leaving"), root.contains("tab-refused")], [[false, false, false, false], false], "as before");
        lay(spec, "standard", { appearance: { allowDragSplit: true } }); take("t1"); drop(1100, 300);
        same(messages("enterSplitView").length + messages("tabDrag").length > 0, true, "a tab still does");
    "#);
}

#[test]
fn a_tab_that_closes_while_its_group_is_dragged_does_not_come_back() {
    sized(r#"
        var shown, update = mb.update;
        mb.update = function (s) { shown = s; update(s); };
        function strip() { return TABS.children.filter(function (el) { return el.id !== "tab-drop-line"; }); }
        function close(id) {
            mb.update(Object.assign({}, shown, { tabs: shown.tabs.filter(function (t) { return t.id !== id; }) }));
        }
        lay("t1 g10 t2:10 t3:10 t4"); take("g10"); drag(110);
        var gone = parts.t3;
        close(3);
        same(strip().indexOf(gone), -1, "closed");
        drop(340);
        same([strip().indexOf(gone), strip().length], [-1, 4], "still closed after the drop");
        same(moves().length, 1, "and the rest of the group has moved");

        lay("t1 g10 t2:10 t4"); take("g10"); drag(110);
        close(2);
        drop(340);
        same([strip().length, moves()], [2, []], "nothing is left of the group");
    "#);
}

#[test]
fn a_full_strip_scrolls_while_a_tab_is_held_at_its_end_and_only_then() {
    sized(r#"
        lay("t1 t2 t3 t4 t5 t6", "standard", { appearance: { allowDragSplit: true } });
        TABS.getBoundingClientRect = function () { return { left: 0, top: 0, right: 500, bottom: 38 }; };
        window.innerWidth = 500;
        var scrolled = 0;
        Object.defineProperty(TABS, "scrollLeft", { get: function () { return scrolled; },
            set: function (v) { scrolled = Math.max(0, Math.min(v, 712)); } });
        take("t1", 100); drag(200);
        wait(500);
        same(scrolled, 0, "the middle of the strip");
        drag(385);
        same(document.getElementById("split-drop-cue").hidden, true, "the end of the strip is no place to split the window");
        wait(100);
        same(scrolled > 0 && scrolled < 712, true, "it goes on by itself");
        wait(3000);
        same([scrolled, moved("t1")], [712, 1010], "to the last tab, which the dragged one reaches");
        same(timers.filter(function (t) { return t.fn && t.at > now && t.at < now + 100; }).length, 0, "and no more frames");
        drop(385);
        same(moves(), [{ cmd: "moveTab", id: 1, index: 5 }]);
        scrolled = 0; lay("t1 t2 t3"); take("t1"); drag(300); fire(document, "keydown", { key: "Escape" });
        wait(1000);
        same(scrolled, 0, "nothing scrolls after the drag");
    "#);
}
