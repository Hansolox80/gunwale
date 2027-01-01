//! The panel that asks for a site, and its keys, run by WebKit's script engine against the stand-in page of
//! `top_bar`. What the real engines do with it is in `engine.rs`.
#![cfg(target_os = "linux")]

use javascriptcore::{Context, ContextExt, ExceptionExt};

const HELPERS: &str = r#"
  Date.now = function () { return 1e6 + now; };
  var PANEL = document.getElementById("panel");
  function show(content) {
    sent = [];
    ov.show(Object.assign({ panel: "prompt", id: 7, site: "mail.example.com", width: 380 }, content));
    wait(1);
  }
  function text(node) { return [node.textContent].concat((node.children || []).map(text)).join(" "); }
  function named(id) {
    var found = [];
    (function look(node) { if (node.id === id) found.push(node); (node.children || []).forEach(look); })(PANEL);
    return found[0];
  }
  function answers() { return messages("promptAnswer").map(function (m) { return [m.id, m.yes, m.remember, m.stop]; }); }
  // What the browser does with a key that nobody took.
  function key(name, held) {
    var e = press(name, Object.assign({ code: name === "Unidentified" ? "Tab" : name }, held));
    var node = document.activeElement, stops = PANEL.querySelectorAll("button, input, textarea");
    if (e.prevented) return;
    if (name === "Enter" && node.tagName === "BUTTON") node.click();
    if (name === " " && (node.tagName === "BUTTON" || node.type === "checkbox")) node.click();
    if (e.code === "Tab") (stops[stops.indexOf(node) + (e.shiftKey ? -1 : 1)] || document.body).focus();
  }
  var RIGHTS = ["location", "notifications", "camera", "microphone", "cameraAndMicrophone", "clipboard", "midi",
    "screens", "fonts", "files", "downloads"].map(function (right) { return { kind: "right", right: right, remember: true }; });
  RIGHTS.push({ kind: "handler", scheme: "mailto", remember: true }, { kind: "handler", scheme: "web+x", remember: true },
    { kind: "outside", scheme: "mailto", message: "mailto:a@b.c", remember: true },
    { kind: "outside", scheme: "zoommtg", message: "zoommtg://x", remember: true });
  var OTHERS = [{ kind: "message", message: "Hi" }, { kind: "confirm", message: "Sure?" },
    { kind: "input", message: "Name?", text: "Ana" }, { kind: "leave" }, { kind: "codecs", system: "Ubuntu", packages: ["gstreamer1.0-libav"], command: "sudo apt install gstreamer1.0-libav" }, { kind: "signIn", message: "Router" }];
"#;

fn run_in(language: &str, scenario: &str) {
    let texts = std::fs::read_to_string(format!("ui/locales/{language}.json")).expect("the texts").replace("{app}", "Browser");
    let start = format!("var FIELDS = {{}}, MB_I18N = {texts}, MB_META = {{ language: '{language}', platform: 'linux', scheme: 'x', hosts: [] }};");
    let context = Context::new();
    for (name, code) in [
        ("texts", &*start),
        ("dom.js", include_str!("top_bar/dom.js")),
        ("common.js", include_str!("../ui/shared/common.js")),
        ("lists.js", include_str!("../ui/pages/lists.js")),
        ("question.js", include_str!("../ui/shared/question.js")),
        ("overlay.js", include_str!("../ui/overlay/overlay.js")),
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

fn run(scenario: &str) {
    run_in("en", scenario);
}

#[test]
fn every_question_about_a_right_names_the_site_and_how_long_the_answer_counts() {
    for (language, _) in gunwale::i18n::available_languages() {
        run_in(
            language,
            r#"RIGHTS.concat(OTHERS).forEach(function (question) {
                 show(question);
                 var what = question.right || question.kind, title = named(PANEL.getAttribute("aria-labelledby"));
                 same(PANEL.getAttribute("role"), "alertdialog", what);
                 if (question.kind !== "leave" && question.kind !== "signIn") same(title.textContent.indexOf("mail.example.com") >= 0, true, what + ": " + title.textContent);
                 same(/permissions\.|dialogs\.|\{\w+\}/.test(text(PANEL)), false, text(PANEL));
                 if (!question.remember) return;
                 var about = PANEL.getAttribute("aria-describedby").split(" ").map(function (id) { return named(id).textContent; });
                 same(about.length >= 2, true, "it says what the site gets, and for how long: " + about);
                 var before = PANEL.querySelectorAll("button").map(function (b) { return b.textContent; });
                 PANEL.querySelectorAll("input")[0].click();
                 var after = PANEL.querySelectorAll("button").map(function (b) { return b.textContent; });
                 same(before[1] !== after[1], true, what + ": the buttons say that it is for good");
               });"#,
        );
    }
}

#[test]
fn the_keyboard_starts_on_the_answer_that_gives_nothing() {
    run(
        r#"RIGHTS.forEach(function (question) {
             show(question);
             var buttons = PANEL.querySelectorAll("button"), what = question.right || question.kind;
             same(document.activeElement === buttons[1], true, what);
             same(buttons[1].className.indexOf("primary") >= 0 && buttons[0].className.indexOf("primary") < 0, true, what);
             wait(600);
             key("Enter");
             same(answers(), [[7, false, false, false]], what);
           });
           show({ kind: "leave" });
           key("Enter");
           same(answers(), [[7, false, false, false]], "stays on the page");"#,
    );
}

#[test]
fn escape_says_no_once_and_does_nothing_else() {
    run(
        r#"RIGHTS.concat(OTHERS).forEach(function (question) {
             show(question);
             if (question.remember) PANEL.querySelectorAll("input")[0].checked = false;
             key("Escape");
             key("Escape");
             same(answers(), [[7, false, false, false]], question.right || question.kind);
             same(sent.filter(function (m) { return m.cmd !== "promptAnswer" && m.cmd !== "overlayReady" && m.cmd !== "overlaySize"; }).map(function (m) { return m.cmd; }), [], "nothing else is told");
           });"#,
    );
}

/// A page can ask right where the person is about to click or to press Enter.
#[test]
fn an_answer_counts_only_when_the_question_could_be_seen() {
    run(
        r#"show({ kind: "right", right: "camera", remember: true });
           var allow = PANEL.querySelectorAll("button")[0];
           allow.click();
           wait(300);
           allow.click();
           same(answers(), [], "too soon");
           wait(300);
           allow.click();
           allow.click();
           same(answers(), [[7, true, false, false]], "and once");

           show({ kind: "right", right: "camera", remember: true });
           wait(600);
           PANEL.querySelectorAll("input")[0].click();
           PANEL.querySelectorAll("button")[0].click();
           same(answers(), [[7, true, true, false]], "for good only with the switch");"#,
    );
}

#[test]
fn tab_stays_in_the_question() {
    run(
        r#"[["Tab", null], ["Tab", { shiftKey: true }], ["Unidentified", { shiftKey: true }]].forEach(function (step) {
             show({ kind: "right", right: "camera", remember: true });
             var stops = PANEL.querySelectorAll("button, input, textarea"), at = [];
             for (var i = 0; i < 4; i++) { key(step[0], step[1]); at.push(stops.indexOf(document.activeElement)); }
             same(at, step[1] ? [1, 0, 2, 1] : [0, 1, 2, 0], step[0]);
           });"#,
    );
}

#[test]
fn a_message_takes_what_was_written() {
    run(
        r#"show({ kind: "input", message: "Name?", text: "Ana" });
           type("Zoe");
           key("Enter");
           same(messages("promptAnswer").map(function (m) { return [m.yes, m.text]; }), [[true, "Zoe"]], "over the first text");

           show({ kind: "confirm", message: "Again?", canStop: true });
           PANEL.querySelectorAll("input")[0].click();
           key("Escape");
           same(answers(), [[7, false, false, true]], "no more messages");

           show({ kind: "signIn", message: "Router" });
           type("ana"); key("Tab"); type("secret"); key("Enter");
           same(messages("promptAnswer").map(function (m) { return [m.yes, m.text, m.password]; }), [[true, "ana", "secret"]], "the sign-in");"#,
    );
}

/// The box of an extension: who it is, where it comes from, what it gets, and "no" under the keyboard.
#[test]
fn an_extension_asks_in_the_same_box() {
    for (language, _) in gunwale::i18n::available_languages() {
        run_in(
            language,
            r#"var more = { kind: "extension", site: "Bitwarden", source: "edge", icon: "", may: [{ text: "privacy", names: [], more: 0 },
                 { text: "sites", names: ["https://a.example/*"], more: 2 }, { text: "everywhere", names: [], more: 0 }] };
               [more, Object.assign({}, more, { may: [] })].forEach(function (question) {
                 show(question);
                 same(PANEL.getAttribute("role"), "alertdialog");
                 same(named(PANEL.getAttribute("aria-labelledby")).textContent.indexOf("Bitwarden") >= 0, true);
                 same(/extensions\.|\{\w+\}/.test(text(PANEL)), false, text(PANEL));
                 var buttons = PANEL.querySelectorAll("button");
                 same(buttons.length, 2);
                 same(document.activeElement === buttons[1], true, "the keyboard is on the answer that gives nothing");
                 key("Enter");
                 same(answers(), [], "not in the first half second");
                 wait(600);
                 key("Enter");
                 same(answers(), [[7, false, false, false]]);
                 show(question);
                 key("Escape");
                 same(answers(), [[7, false, false, false]]);
                 show(question);
                 wait(600);
                 PANEL.querySelectorAll("button")[0].click();
                 same(answers(), [[7, true, false, false]]);
               });
               show(more);
               var said = PANEL.getAttribute("aria-describedby").split(" ").map(function (id) { return text(named(id)); }).join(" ");
               ["privacy", "sites", "everywhere"].forEach(function (what) { same(said.indexOf(MB.t("extensions.may." + what)) >= 0, true, said); });
               same(said.indexOf(MB.t("extensions.from.edge")) >= 0, true, said);"#,
        );
    }
}

/// Which ones are in the toolbar can be seen without reading, and a click changes only its own pin.
#[test]
fn a_pin_says_how_it_stands_and_changes_in_its_place() {
    for (language, _) in gunwale::i18n::available_languages() {
        run_in(
            language,
            r#"function list(on) {
                 var item = function (id, pinned, enabled) {
                   return { id: id, name: "Name " + id, icon: "", source: "own", enabled: enabled, pinned: pinned, asks: false, failed: false, may: [], granted: [] };
                 };
                 return { panel: "extensions", width: 340, runs: true, items: [item("a", on, true), item("b", false, true), item("c", true, false)] };
               }
               function pins() { return PANEL.querySelectorAll("button").filter(function (b) { return b.getAttribute("aria-pressed"); }); }
               function state(pin) { return [pin.classList.contains("on"), pin.getAttribute("aria-pressed"), pin.title === MB.t("extensions.pinned")]; }
               ov.show(list(false));
               var pin = pins()[0];
               same(pins().length, 2, "one that is off has no button in the toolbar");
               same(PANEL.textContent === undefined || text(PANEL).indexOf(MB.t("extensions.off")) >= 0, true, "and says so");
               same(state(pin), [false, "false", false]);
               same(pin.getAttribute("aria-label"), "Name a: " + MB.t("extensions.notPinned"));
               pin.focus();
               sent = [];
               pin.click();
               same(state(pin), [true, "true", true], "at once");
               same(messages("extension").map(function (m) { return [m.act, m.id, m.mark]; }), [["pin", "a", "on"]]);
               ov.update(list(true));
               same(pins()[0] === pin && document.activeElement === pin, true, "the same row, with the focus");
               // Ten quick clicks, and the answers come after them.
               for (var i = 0; i < 10; i++) pin.click();
               same(state(pin), [true, "true", true]);
               for (i = 0; i < 10; i++) ov.update(list(i % 2 === 1));
               same(state(pin), [true, "true", true]);
               same(pins()[0] === pin, true);
               // Changed in another window.
               ov.update(list(false));
               same(state(pin), [false, "false", false]);
               // Another list is drawn again.
               var other = list(false);
               other.items.pop();
               ov.update(other);
               same(pins()[0] === pin, false);"#,
        );
    }
}

#[test]
fn what_an_extension_cannot_do_is_said_before_what_it_may() {
    for (language, _) in gunwale::i18n::available_languages() {
        run_in(
            language,
            r#"var review = { id: "x", mark: "m", name: "Monkey", version: "1", icon: "", isUpdate: false,
                              may: [{ text: "userScripts", names: [] }], lacks: ["scripts"], source: "chrome" };
               show({ panel: "extensions", width: 340, items: [], review: review });
               var body = PANEL.children[1], first = body.children[0];
               same(first.className, "note warn", "a warning comes first: " + text(body));
               same(first.textContent, MB.t("extensions.warns.scripts"));
               same(first.textContent.indexOf("extensions."), -1, first.textContent);
               same(PANEL.getAttribute("aria-describedby").split(" ")[0], first.id, "a screen reader hears it first");
               function labels() { return PANEL.querySelectorAll("button").map(function (b) { return b.textContent; }); }
               same(labels().join("|"), MB.t("extensions.cancel") + "|" + MB.t("extensions.acceptAnyway"));
               review.lacks = [];
               show({ panel: "extensions", width: 340, items: [], review: review });
               same(PANEL.querySelectorAll("p").filter(function (p) { return p.className === "note warn"; }).length, 0, text(PANEL));
               same(labels().join("|"), MB.t("extensions.cancel") + "|" + MB.t("extensions.accept"));"#,
        );
    }
}

/// It names the package and gives the command. The page that failed never gets to say what is copied.
#[test]
fn a_missing_codec_has_its_package_and_its_command() {
    for (language, _) in gunwale::i18n::available_languages() {
        run_in(
            language,
            r#"var ASKS = OTHERS.filter(function (q) { return q.kind === "codecs"; })[0];
               show(ASKS);
               same(text(PANEL).indexOf("Ubuntu") > 0 && text(PANEL).indexOf("sudo apt install gstreamer1.0-libav") > 0, true, text(PANEL));
               var buttons = PANEL.querySelectorAll("button");
               buttons[0].click();
               same([messages("copyVideoCommand").length, buttons[0].textContent, answers()], [1, MB.t("videos.copied"), []], "copied, and still open");
               same(messages("copyVideoCommand")[0], { cmd: "copyVideoCommand" }, "no text goes along");
               buttons[1].click();
               same(answers(), [[7, true, false, false]], "done");
               show({ kind: "codecs", system: "", packages: ["gst-libav"], command: null });
               same(PANEL.querySelectorAll("button").length, 1, "nothing to copy where no command is known");
               same(text(PANEL).indexOf(MB.t("videos.noCommand")) > 0, true, text(PANEL));"#,
        );
    }
}

/// The list used to be gone as soon as somebody asked what can be done with one of its rows.
#[test]
fn what_can_be_done_with_a_bookmark_unfolds_in_the_open_list() {
    run(r#"Element.prototype.closest = function (q) { return q === ".menu-item" && this.entry ? this : null; };
           show({ panel: "contextMenu", items: [
             { label: "Up", icon: "back", action: "bookmarksMenu" },
             { label: "Inside", icon: "folder", action: "bookmarksMenu", value: "2" },
             { label: "One", page: "https://one.example/" }] });
           function rows() { return PANEL.querySelectorAll(".menu-item"); }
           function names() { return rows().map(function (r) { return r.entry.item.label; }).join(" "); }
           function ask(row) { fire(PANEL, "contextmenu", { target: row }); }
           function asked() { return messages("contextMenuAction").map(function (m) { return [m.action, m.value || m.url]; }); }
           var up = rows()[0], folder = rows()[1], page = rows()[2];
           ask(up);
           same(asked(), [], "the way back has nothing to offer");
           ask(folder);
           ov.showOptions([{ label: "Rename", action: "renameBookmarkFolder", value: "2" },
             { label: "Delete", action: "deleteBookmarkFolder", value: "2", confirm: "Sure?" }]);
           same(names(), "Up Inside Rename Delete One", "under the folder, and the list stays");
           ask(page);
           ov.showOptions([{ label: "Move", submenu: [{ label: "Work", action: "moveBookmark", value: "1" }] }]);
           same(names(), "Up Inside One Move", "one at a time");
           fire(PANEL, "click", { target: rows()[3], button: 0 });
           same(names(), "Up Inside One Move Work", "with a menu of its own");
           ov.showOptions([{ label: "Late", action: "x" }]);
           same(names(), "Up Inside One Move Work", "nobody asked");
           ask(page);
           same(names(), "Up Inside One", "again folds it");
           same(asked(), [["folderOptions", "2"], ["bookmarkOptions", "https://one.example/"]], "what Rust is asked");
           ask(folder);
           ov.showOptions([{ label: "Delete", action: "deleteBookmarkFolder", value: "2", confirm: "Sure?" }]);
           sent = [];
           fire(PANEL, "click", { target: rows()[2], button: 0 });
           same(asked(), [], "the first click only asks");
           fire(PANEL, "click", { target: rows()[2], button: 0 });
           same(asked(), [["deleteBookmarkFolder", "2"]], "the second one deletes");"#);
}

/// A list that scrolls: Chromium would scroll with the middle button there, and the click never came.
#[test]
fn the_middle_button_opens_a_bookmark_of_a_menu_and_never_scrolls() {
    run(r#"Element.prototype.closest = function (q) { return q === ".menu-item" && this.entry ? this : null; };
           show({ panel: "contextMenu", items: [
             { label: "One", page: "https://one.example/" }, { label: "Copy", action: "copyLink" }] });
           var rows = PANEL.querySelectorAll(".menu-item");
           function press(row, button) { return fire(PANEL, "mousedown", { target: row, button: button }).prevented; }
           same([press(rows[0], 1), press(rows[0], 0), press(rows[1], 1)], [true, false, false], "only for a bookmark");
           fire(PANEL, "auxclick", { target: rows[0], button: 1 });
           same(messages("contextMenuAction").map(function (m) { return [m.action, m.url]; }),
             [["openLinkNewTab", "https://one.example/"]], "a tab of its own");"#);
}
