//! What the engine has no answer for, told to an extension by our part of it: the real script, run by
//! WebKit's script engine with a small stand-in for what Chromium gives an extension.
#![cfg(target_os = "linux")]

use gunwale::extensions::{page_script, side_script};
use javascriptcore::{Context, ContextExt, ExceptionExt};

const MARK: &str = "0123456789abcdef0123456789abcdef";

/// As the engine sees it: each page is the one tab of a window of the type "popup". The panel is window 9,
/// the page behind it window 7, another page window 5.
const CHROME: &str = r#"
    var self = this, navigator = {}, name = "", sent = [], made = [], listeners = [], clicks = [], created = [], removed = [];
    var badges = {}, updates = [], focusing = [], commands = [], waits = [];
    var setTimeout = function () {}, clearTimeout = function () {};
    function URL(address) { this.href = address; }
    var pages = [{ id: 50, windowId: 5 }, { id: 70, windowId: 7 }, { id: 90, windowId: 9 }], focused = 7;
    function tabs(info) {
        return pages.filter(function (tab) {
            if (info.windowType && info.windowType !== "popup") return false;
            if (info.lastFocusedWindow || info.currentWindow) return tab.windowId === focused;
            return info.windowId === undefined || tab.windowId === info.windowId;
        });
    }
    function event(list) {
        return {
            addListener: function (f) { list.push(f); },
            removeListener: function (f) { list.splice(list.indexOf(f), 1); },
            dispatch: function (what) { clicks.push(what.id); },
        };
    }
    var chrome = {
        runtime: {
            id: "x", getURL: function (path) { return "x://" + path; }, onMessage: event(listeners),
            sendMessage: function (message) { sent.push(message); return Promise.resolve(); },
            getManifest: function () { return { options_page: "o.html", permissions: ["tabs", "storage"], host_permissions: ["https://a.test/*"] }; }, openOptionsPage: function () {},
        },
        tabs: {
            query: function (info) { return Promise.resolve(tabs(info)); },
            getCurrent: function () { return Promise.resolve(pages[2]); },
            create: function (info) { made.push(decodeURIComponent(info.url)); return Promise.resolve(); },
            onCreated: event(created),
            remove: function (ids) { removed.push("tabs " + ids.join()); return Promise.resolve(); },
        },
        windows: {
            WINDOW_ID_CURRENT: -2, create: function () {},
            remove: function (id) { return Promise.reject(new Error("the engine closes the window of the browser: " + id)); },
            update: function (id, info) { updates.push([id, JSON.stringify(info)].join()); return Promise.resolve({ id: id }); },
            getLastFocused: function () { return Promise.resolve({ id: focused }); },
            onFocusChanged: event(focusing),
        },
        extension: { getViews: function () { return []; } },
        action: {
            onClicked: event([]),
            setBadgeText: function (info) { badges[info.tabId || 0] = info.text; return Promise.resolve(); },
            getBadgeText: function (info) { return Promise.resolve(info.tabId in badges ? badges[info.tabId] : badges[0] || ""); },
            setBadgeBackgroundColor: function () { return Promise.resolve(); },
            getBadgeBackgroundColor: function () { return Promise.resolve([1, 2, 3, 255]); },
        },
        commands: { onCommand: { dispatch: function (name, tab) { commands.push(name + ":" + tab.id); } } },
        permissions: {
            contains: function (info) { return Promise.resolve(info.permissions.join() === "tabs"); },
            request: function () { throw "the engine asks in a window of its own"; },
            getAll: function () {
                return Promise.resolve({ permissions: ["tabs", "privacy"], origins: ["https://a.test/*", "https://old.test/*"] });
            },
            remove: function (info) { removed.push((info.permissions || info.origins).join()); return (info.permissions || [])[0] === "tabs" ? Promise.reject("required") : Promise.resolve(true); },
        },
        management: { uninstallSelf: function () { throw "engine"; }, uninstall: function () { throw "engine"; } },
    };
    function what() { return made.map(function (address) { return address.split('#')[1].replace(/"n":"[a-z0-9]+"/, '"n":1'); }); }
    var got = [];
    function ids(info) { chrome.tabs.query(info).then(function (found) { got.push(found.map(function (t) { return t.id; }).join()); }); }
"#;

/// Runs our script, in the panel or not, and then each step, with everything that waits done in between.
fn run(panel: bool, steps: &[&str]) -> String {
    run_in(panel.then_some(true), steps)
}

fn run_in(panel: Option<bool>, steps: &[&str]) -> String {
    let context = Context::new();
    let script = page_script(MARK, panel).replace("window.name", "self.name");
    for code in [CHROME, &script].iter().chain(steps) {
        let _ = context.evaluate(code);
        if let Some(e) = context.exception() {
            panic!("{}: {code}", e.message().unwrap_or_default());
        }
    }
    context.evaluate("JSON.stringify(got)").map(|v| v.to_string()).unwrap_or_default()
}

#[test]
fn the_page_on_the_screen_is_the_one_behind_the_panel() {
    let asks = [
        "focused = 9",
        "ids({ active: true, currentWindow: true })",
        "ids({ active: true, lastFocusedWindow: true, windowType: 'normal' })",
        "ids({ windowId: chrome.windows.WINDOW_ID_CURRENT })",
        "ids({ windowType: 'normal' })",
        "chrome.tabs.query({ currentWindow: true }, function (found) { got.push(found[0].id); })",
    ];
    assert_eq!(run(true, &asks), r#"["70","70","70","50,70,90",70]"#);
    // The background part learns it from the panel.
    let note = format!("listeners[0]({{ '{MARK}': {{ windows: {{ own: 9, front: pages[1] }} }} }})");
    assert_eq!(run(false, &[&[note.as_str()], &asks[..]].concat()), r#"["70","70","70","50,70,90",70]"#);
    // Without a panel the engine knows best.
    assert_eq!(run(false, &["focused = 5", asks[1]]), r#"["50"]"#);
    assert_eq!(run(false, &[&note, "focused = 5", asks[1]]), r#"["50"]"#);
}

/// Dark Reader named the site of the tab before, on the New Tab page (seen on Windows 11).
#[test]
fn a_new_tab_behind_the_panel_is_not_the_page_that_was_there_before() {
    let asks = [
        "function page(info) { chrome.tabs.query(info).then(function (found) { got.push(found.map(function (t) { return t.url; }).join()); }); }",
        "page({ active: true, currentWindow: true })",
        "page({ active: true, lastFocusedWindow: true, windowType: 'normal' })",
        "page({ currentWindow: true, url: 'https://*/*' })",
        "got.push(sent[0]['0123456789abcdef0123456789abcdef'].windows.front.id)",
        "ids({ windowType: 'normal' })",
    ];
    assert_eq!(run_in(Some(false), &asks), r#"["chrome://newtab/","chrome://newtab/","",-1,"50,70,90"]"#);
}

/// Bitwarden was 25 pixels wide: it doesn't ask for a width in a tab.
#[test]
fn the_panel_is_no_tab() {
    let steps = [
        "chrome.tabs.getCurrent().then(function (tab) { got.push(!tab); })",
        "got.push(chrome.extension.getViews({ type: 'popup' })[0] === self, chrome.extension.getViews().length)",
    ];
    assert_eq!(run(true, &steps), "[true,true,0]");
    assert_eq!(run(false, &steps), "[false,false,0]");
}

#[test]
fn the_browser_opens_what_an_extension_asks_for() {
    let steps = [
        "chrome.tabs.create({ url: 'https://a.test/?q=1#x', active: false }).then(function (tab) { got.push(tab.id); })",
        "chrome.runtime.openOptionsPage()",
        "made.forEach(function (address) { got.push(address.replace(/^x:\\/\\/[0-9a-f]{32}/, '')); })",
        "created[0]({ id: 99 })",
    ];
    assert_eq!(run(false, &steps), r##"[".html#-https://a.test/?q=1#x",".html#+o.html",99]"##);
}

/// Bitwarden asks for a passkey in a window of its own: it came as a tab (1.0-b9).
#[test]
fn a_popup_of_an_extension_is_a_small_window() {
    let steps = [
        "chrome.windows.create({ url: 'x://ask.html#/a', type: 'popup', width: 380, height: 630 })\
         .then(function (made) { got.push([made.type, made.id, made.tabs[0].id].join()); })",
        "chrome.windows.create({ url: ['x://ask.html'], type: 'popup' }, function (made) { got.push(made.type); })",
        "chrome.windows.create({ url: 'https://a.test/', type: 'popup' }).then(function (made) { got.push(made.type); })",
        "chrome.windows.create({ url: 'x://ask.html' })",
        "got.push.apply(got, what())",
        "created.slice().forEach(function (tell) { tell({ id: 99, windowId: 98 }); })",
    ];
    let asked = r##""={\"u\":\"x://ask.html","={\"u\":\"x://ask.html\"}","+https://a.test/","+x://ask.html""##;
    assert_eq!(run(false, &steps), format!(r#"[{asked},"popup,98,99","popup","normal"]"#));
    // `what` stops at the "#" of the address: the size comes after it.
    let whole = [steps[0], "got.push(made[0].split('html#={')[1])"];
    assert_eq!(run(false, &whole), r##"["\"u\":\"x://ask.html#/a\",\"w\":380,\"h\":630}"]"##);
}

/// The engine would close the window of the browser, with all its tabs (1.0-b9).
#[test]
fn a_window_that_an_extension_closes_is_only_its_page() {
    let steps = [
        "removed.length = 0",
        "chrome.windows.remove(7).then(function () { got.push(removed.join()); })",
        "chrome.windows.remove(1).catch(function (e) { got.push(e.message); })",
    ];
    assert_eq!(run(false, &steps), r#"["tabs 70","the engine closes the window of the browser: 1"]"#);
}

/// The engine moved the page out of our window, which stayed empty: Bitwarden sets its width at the start.
#[test]
fn an_extension_moves_no_page_inside_of_its_window() {
    let steps = [
        "chrome.windows.update(7, { width: 480 }, function (window) { got.push(window.id); })",
        "chrome.windows.update(7, { left: 1, top: 2, height: 3, state: 'fullscreen', focused: true })",
        "chrome.windows.update(7, { state: 'maximized' })",
        "got.push.apply(got, updates)",
    ];
    assert_eq!(run(false, &steps), r#"[7,"7,{}","7,{\"focused\":true}","7,{\"state\":\"maximized\"}"]"#);
}

#[test]
fn a_use_of_the_button_reaches_the_background_part_with_the_page() {
    let note = format!("listeners[0]({{ '{MARK}': {{ click: true, windows: {{ own: 9, front: pages[1] }} }} }})");
    assert_eq!(run(false, &[&note, "got = clicks"]), "[70]");
    let other = "listeners[0]({ other: { click: true } }); listeners[0]('x'); got = clicks";
    assert_eq!(run(false, &[other]), "[]");
}

/// The engine never hears of it: it would open a white window of its own.
#[test]
fn the_browser_asks_for_more_rights_and_not_the_engine() {
    let ask = "chrome.permissions.request({ permissions: ['privacy'] }).then(function (yes) { got.push(yes); })";
    let steps = [
        ask,
        "chrome.permissions.request({ permissions: ['tabs'] }, function (yes) { got.push(yes); })",
        "got.push(what()); var number = /\"n\":\"(\\w+)\"/.exec(made[0])[1]",
        &format!("self['{MARK}'].no('other'); self['{MARK}'].no('toString')"),
        "got.push('waits')",
        &format!("self['{MARK}'].no(number); self['{MARK}'].no(number)"),
    ];
    for panel in [true, false] {
        assert_eq!(run(panel, &steps), r##"[true,["?{\"permissions\":[\"privacy\"],\"origins\":[],\"n\":1}"],"waits",false]"##);
    }
    // Without a click of the person there is no question, as in the engine.
    let idle = "self.navigator = { userActivation: { isActive: false } }; got.push(made.length)";
    let refused = "chrome.permissions.request({ permissions: ['privacy'] }).catch(function (e) { got.push(e.message, made.length); })";
    assert_eq!(run(false, &[idle, refused]), r#"[0,"This function must be called during a user gesture",0]"#);
}

#[test]
fn an_extension_gives_rights_back_and_asks_before_it_goes() {
    let steps = [
        "chrome.permissions.remove({ permissions: ['x'] }).then(function (done) { got.push(done); })",
        "chrome.permissions.remove({ permissions: ['tabs'] }).then(function (done) { got.push(done); })",
        "chrome.management.uninstallSelf()",
        "chrome.management.uninstall('another').catch(function () { got.push('refused'); })",
        "got.push(what())",
    ];
    assert_eq!(run(false, &steps), r##"[true,false,"refused",["!{\"permissions\":[\"tabs\"]}","x{\"n\":1}"]]"##);
}

/// Seen in WebView2 159: a right that was taken back came back with the next start of the extension.
#[test]
fn the_engine_forgets_what_the_person_took_back() {
    assert_eq!(run(false, &["got = removed"]), r#"["privacy","https://old.test/*"]"#);
}

/// The page of a store, as the script finds it: the store of Edge without anything, the store of Chrome with
/// what the engine gives it.
fn in_a_store(origin: &str, native: bool, steps: &[&str]) -> String {
    let context = Context::new();
    let id = "a".repeat(32);
    let page = format!(
        r#"var window = this, location = {{ origin: "{origin}" }}, TOKEN = "t", sent = [], got = [], ID = "{id}", OTHER = "{}";
           var setTimeout = function () {{}}, engine = function () {{ got.push("the engine asks"); }};
           function send(text) {{ var m = JSON.parse(text); got.push(m.act + ":" + (m.id === ID ? "ID" : m.id)); }}
           function says() {{ window.answers.apply(null, arguments); }}
           var chrome = {native} ? {{ webview: {{}}, runtime: {{}}, webstorePrivate: {{ beginInstallWithManifest3: engine, getPreferences: 1 }},
             management: {{ uninstall: engine, onEnabled: 1 }} }} : {{ webview: {{}} }};"#,
        "b".repeat(32)
    );
    let script = gunwale::extensions::store_script("answers");
    for code in [page.as_str(), &script].iter().chain(steps) {
        let _ = context.evaluate(code);
        if let Some(e) = context.exception() {
            panic!("{}: {code}", e.message().unwrap_or_default());
        }
    }
    context.evaluate("JSON.stringify(got)").map(|v| v.to_string()).unwrap_or_default()
}

const EDGE: &str = "https://microsoftedge.microsoft.com";
const CHROME_STORE: &str = "https://chromewebstore.google.com";

#[test]
fn only_the_two_stores_find_what_their_buttons_need() {
    let finds = "got.push(typeof chrome.webstorePrivate, typeof chrome.management, typeof window.answers)";
    for origin in ["https://example.com", "https://www.microsoft.com", "https://microsoftedge.microsoft.com.example", "http://chromewebstore.google.com"] {
        assert_eq!(in_a_store(origin, false, &[finds]), r#"["undefined","undefined","undefined"]"#, "{origin}");
    }
    assert_eq!(in_a_store(EDGE, false, &[finds]), r#"["object","object","function"]"#);
    assert_eq!(in_a_store(CHROME_STORE, true, &["got.push(chrome.webstorePrivate.getPreferences, chrome.management.onEnabled)"]), "[1,1]");
}

/// As the page of the store of Edge does it (`helper.js`, December 2026).
#[test]
fn the_button_of_a_store_leads_to_our_box() {
    let page = [
        "chrome.management.onInstalled.addListener(function (e) { got.push('installed ' + (e.id === ID) + e.type + e.enabled); })",
        "chrome.management.onUninstalled.addListener(function (id) { got.push('gone ' + (id === ID)); })",
        "chrome.management.getAll(function (all) { got.push(all.length); })",
        "says('here', '', false, true)",
        "chrome.webstorePrivate.beginInstallWithManifest3({ id: ID, manifest: '{}' }, function (e) { got.push(e); if (!e) chrome.webstorePrivate.completeInstall(ID, function () { got.push('complete'); }); })",
    ];
    let no = ["says('add', '', false, false)", "says('add', '', false, false)"];
    let yes = ["says('add', ID, true, true)", "chrome.management.getAll(function (all) { got.push(all[0].enabled); })", "says('here', ID, true, true)"];
    for (origin, native) in [(EDGE, false), (CHROME_STORE, true)] {
        let run = |end: &[&str]| in_a_store(origin, native, &[&page[..], end].concat());
        assert_eq!(run(&no), r#"["list:",0,"add:ID","user_cancelled"]"#);
        assert_eq!(run(&yes), r#"["list:",0,"add:ID","installed trueextensiontrue","","complete","list:",true]"#);
    }
}

#[test]
fn the_button_of_a_store_removes_only_after_a_yes() {
    let asks = [
        "says('here', ID, true, true)",
        "chrome.management.onUninstalled.addListener(function (id) { got.push('gone ' + (id === ID)); })",
        "chrome.management.uninstall(ID, null, function () { got.push(chrome.runtime.lastError ? chrome.runtime.lastError.message : 'fine'); })",
    ];
    let run = |end: &str| in_a_store(CHROME_STORE, true, &[&asks[..], &[end, "got.push(!chrome.runtime.lastError)"]].concat());
    assert_eq!(run("says('remove', ID, true, false)"), r#"["remove:ID","The person said no.",true]"#);
    assert_eq!(run("says('remove', '', false, true)"), r#"["remove:ID","gone true","fine",true]"#);
    // What is no id of an extension never leaves the page.
    let odd = r#"chrome.webstorePrivate.beginInstallWithManifest3({ id: '","act":"list' }, engine)"#;
    assert_eq!(in_a_store(EDGE, false, &[odd]), r#"["add:"]"#);
}

/// The page goes on to another extension without a load.
#[test]
fn a_store_hears_only_of_the_extension_on_its_page() {
    let steps = [
        "says('here', ID, true, true)",
        "says('here', OTHER, false, true)",
        "chrome.management.getAll(function (all) { got.push(all.length, all[0].id === OTHER, all[0].enabled); })",
        "chrome.webstorePrivate.getExtensionStatus(ID, '{}', function (s) { got.push(s); })",
        "chrome.webstorePrivate.getExtensionStatus(OTHER, '{}', function (s) { got.push(s); })",
        "says('here', OTHER, false, true)",
    ];
    assert_eq!(in_a_store(EDGE, false, &steps), r#"["list:","list:","list:",1,true,false,"installable","disabled"]"#);
}

/// The number on the button: told once it is set, and again only when another one is on the screen.
#[test]
fn the_number_on_the_button_is_told_to_the_browser() {
    // The timer of the report.
    let timer = "setTimeout = function (work) { waits.push(work); return waits.length; };";
    let script = page_script(MARK, None).replace("window.name", "self.name");
    let context = Context::new();
    let run = |code: &str| {
        let _ = context.evaluate(code);
        if let Some(e) = context.exception() {
            panic!("{}: {code}", e.message().unwrap_or_default());
        }
    };
    [CHROME, timer, &script].iter().for_each(|code| run(code));
    let report = "waits.splice(0).forEach(function (work) { work(); })";
    let told = "got = made.map(function (a) { return decodeURIComponent(a.split('#')[1]); }); made.length = 0;";
    let after = |code: &str| {
        run(code);
        run(report);
        run("0");
        run(told);
        context.evaluate("JSON.stringify(got)").map(|v| v.to_string()).unwrap_or_default()
    };
    // Nothing is watched and nothing is sent until a number is set.
    assert_eq!(after("got = [focusing.length]"), "[]");
    assert_eq!(after("chrome.action.setBadgeText({ text: '5' }); chrome.action.setBadgeText({ text: '12345' });"),
        r#"["*{\"t\":\"1234\",\"c\":[1,2,3,255]}"]"#);
    assert_eq!(after("chrome.action.setBadgeText({ text: '12345' });"), "[]", "the same again");
    assert_eq!(after("chrome.action.setBadgeText({ text: '9', tabId: 50 }); focused = 5; focusing[0](5);"),
        r#"["*{\"t\":\"9\",\"c\":[1,2,3,255]}"]"#, "the number of the tab in front");
    assert_eq!(after("chrome.action.setBadgeText({ text: '', tabId: 50 });"), r#"["*{\"t\":\"\",\"c\":[]}"]"#);
}

#[test]
fn a_command_of_the_keys_reaches_the_background_part() {
    let note = format!("listeners[0]({{ '{MARK}': {{ command: 'say', windows: {{ own: 9, front: pages[1] }} }} }})");
    assert_eq!(run(false, &[&note, "got = commands.concat(clicks)"]), r#"["say:70"]"#);
    let panel = format!("self['{MARK}']('say'); 0");
    let said = format!("got = sent.filter(function (m) {{ return m['{MARK}'].command; }}).map(function (m) {{ return [m['{MARK}'].command, m['{MARK}'].click]; }})");
    let out = run(true, &[&panel, &said]);
    assert_eq!(out, r#"[["say",false]]"#);
}

/// What the engine has of a side panel: functions, and nothing that shows.
const SIDE_PANEL: &str = r#"
    var opens = false, refused = "";
    chrome.sidePanel = {
        open: function () { return Promise.reject(new Error("`sidePanel.open()` may only be called in response to a user gesture.")); },
        getOptions: function () { return Promise.resolve({ enabled: true, path: "side.html" }); },
        getPanelBehavior: function () { return Promise.resolve({ openPanelOnActionClick: opens }); },
    };
"#;

fn with_side_panel(script: &str, steps: &[&str]) -> String {
    let context = Context::new();
    let script = script.replace("window.name", "self.name");
    for code in [CHROME, SIDE_PANEL, &script].iter().chain(steps) {
        let _ = context.evaluate(code);
        if let Some(e) = context.exception() {
            panic!("{}: {code}", e.message().unwrap_or_default());
        }
    }
    context.evaluate("JSON.stringify(got)").map(|v| v.to_string()).unwrap_or_default()
}

/// The engine draws no side panel: the browser is asked, as often as Chrome would open one.
#[test]
fn the_browser_is_asked_for_the_side_panel() {
    let click = format!("listeners[0]({{ '{MARK}': {{ click: true, windows: {{ own: 9, front: pages[1] }} }} }})");
    let script = page_script(MARK, None);
    let asked = "got = [what(), clicks.join(), refused]";
    let open = "chrome.sidePanel.open({ windowId: 7 }).catch(function (e) { refused = 'refused'; })";
    // The button of an extension that said its button opens the panel: no other news of the click.
    assert_eq!(with_side_panel(&script, &["opens = true", &click, "0", asked]), r#"[["^~side.html"],"",""]"#);
    // One that opens it in its own answer to the click, which the engine can't see.
    let own = format!("chrome.action.onClicked.dispatch = function () {{ clicks.push(1); {open}; }}");
    assert_eq!(with_side_panel(&script, &[&own, &click, "0", "0", asked]), r#"[["^+side.html"],"1",""]"#);
    // Out of nowhere it gets the no of the engine.
    assert_eq!(with_side_panel(&script, &[open, "0", asked]), r#"[[],"","refused"]"#);
}

#[test]
fn the_side_panel_follows_the_page_in_front() {
    let steps = [
        "focused = 9",
        "ids({ active: true, currentWindow: true })",
        "focused = 5; focusing[0](5); focusing[0](9); focusing[0](-1)",
        "0",
        "ids({ active: true, currentWindow: true })",
        "chrome.tabs.getCurrent().then(function (tab) { got.push(!tab, chrome.extension.getViews().length) })",
    ];
    assert_eq!(with_side_panel(&side_script(MARK), &steps), r#"["70","50",true,0]"#);
}

/// The keyboard can be anywhere when the side panel opens: in no page that the engine knows, in the panel
/// of the button that asked for it, or in the side panel itself. None of those is the page in front: the
/// browser gives that page the keyboard, and the side panel takes it from there.
#[test]
fn a_side_panel_waits_for_the_page_in_front() {
    let front = "ids({ active: true, currentWindow: true })";
    let told = format!("got.push(sent.filter(function (m) {{ return m['{MARK}']; }}).map(function (m) {{ var w = m['{MARK}'].windows; return w.front && w.front.id; }}).join())");
    for before in ["focused = 0", "pages[0].url = 'x://popup.html'; focused = 5", "focused = 9"] {
        let script = format!("{before}; {}", side_script(MARK));
        let steps = [front, "0", "focused = 7; focusing[0](7)", "0", front, told.as_str()];
        // The background part hears of the page too, and never of a page of the extension.
        assert_eq!(with_side_panel(&script, &steps), r#"["","70","70"]"#, "{before}");
    }
}
