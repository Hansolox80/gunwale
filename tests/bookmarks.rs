//! The page of the bookmarks, run by WebKit's script engine against the stand-in page of `top_bar`.
#![cfg(target_os = "linux")]

use javascriptcore::{Context, ContextExt, ExceptionExt};

const START: &str = r#"
  var FIELDS = { query: 100 }, MB_I18N = {}, MB_META = { language: "en", platform: "linux", scheme: "x", hosts: [] };
"#;

// What the lists need and the top bar doesn't.
const PAGE: &str = r#"
  Object.defineProperty(Element.prototype, "content", { get: function () { return this; } });
  Element.prototype.cloneNode = function () { return new Element(this.tagName); };
  document.getElementsByClassName = function () { return []; };
  if (typeof location === "undefined") location = { hash: "", pathname: "/" };
  function Option(text, value) { var o = new Element("option"); o.textContent = text; o.value = value; return o; }
"#;

const HELPERS: &str = r#"
  var all = ["a", "b", "c", "d", "e", "f"].map(function (n) { return { url: "https://" + n + ".example/", title: n }; });
  function rows() {
    var out = [];
    (function look(el) {
      if ((" " + el.className + " ").indexOf(" list-row ") >= 0) out.push(el);
      else el.children.forEach(look);
    })(document.getElementById("list"));
    return out;
  }
  function names() { return rows().map(function (r) { return r.dataset.url.slice(8, 9); }).join(""); }
  // What a pointer that stays where it is does: `count` is what the engine says for clicks in one place.
  function click(count, at) {
    var buttons = rows()[1].querySelectorAll(".row-action");
    fire(buttons[buttons.length - 1], "click", { detail: count, timeStamp: at });
  }
  function expect(what, got, wanted) { if (got !== wanted) throw new Error(what + ": " + got + ", not " + wanted); }
  mbReceive({ type: "bookmarks", items: all, folders: [] });
"#;

fn run(scenario: &str) {
    let context = Context::new();
    for (name, code) in [
        ("texts", START),
        ("dom.js", include_str!("top_bar/dom.js")),
        ("page", PAGE),
        ("common.js", include_str!("../ui/shared/common.js")),
        ("lists.js", include_str!("../ui/pages/lists.js")),
        ("bookmarks.js", include_str!("../ui/pages/bookmarks.js")),
        ("helpers", HELPERS),
        ("scenario", scenario),
    ] {
        let _ = context.evaluate_with_source_uri(code, name, 1);
        if let Some(e) = context.exception() {
            let file = e.source_uri().unwrap_or_default();
            panic!("{file}:{}: {}", e.line_number(), e.message().unwrap_or_default());
        }
    }
}

/// In 1.0-b8 every click after the first was taken for the end of a double click, until the person paused.
#[test]
fn clicks_in_a_row_remove_one_bookmark_each() {
    run(r#"
      [1, 2, 3, 4].forEach(function (n) { click(n, 1000 + 300 * n); });
      expect("300 ms apart", names(), "af");
    "#);
    run(r#"
      [1, 2, 3, 4].forEach(function (n) { click(n, 1000 + 120 * n); });
      expect("a quick hand loses only the second click", names(), "aef");
    "#);
    run(r#"
      click(1, 1000); click(2, 1150);
      expect("a double click removes one", names(), "acdef");
    "#);
}

/// A list that was on its way when a bookmark was removed still has it.
#[test]
fn an_older_list_brings_no_removed_bookmark_back() {
    run(r#"
      click(1, 1000);
      mbReceive({ type: "bookmarks", items: all, folders: [] });
      expect("the older list", names(), "acdef");
      mbReceive({ type: "bookmarks", items: all.filter(function (b) { return b.title !== "b"; }), folders: [] });
      expect("the new one", names(), "acdef");
      mbReceive({ type: "bookmarks", items: all, folders: [] });
      expect("saved again later", names(), "abcdef");
    "#);
}

/// "New folder here…" of the bar's menus leads to the field, inside the folder that it was asked for.
#[test]
fn a_menu_of_the_bar_opens_the_field_for_a_new_folder() {
    run(r##"
      var folders = [{ id: 7, name: "Work", parentId: null, position: 0 }], sent = [];
      MB.send = function (m) { sent.push(m); };
      history = { replaceState: function () { location.hash = ""; } };
      function ask(hash, name) {
        location.hash = hash;
        mbReceive({ type: "bookmarks", items: all, folders: folders });
        expect("the field " + hash, document.getElementById("new-folder-form").hidden, !name);
        if (!name) return;
        document.getElementById("new-folder-name").value = name;
        fire(document.getElementById("new-folder-form"), "submit", {});
        return sent.filter(function (m) { return m.cmd === "createBookmarkFolder"; }).pop().parentId;
      }
      // The field for another name, which is in the list of folders.
      function field() { return document.getElementById("folder-list").querySelectorAll(".field")[0]; }
      document.getElementById("new-folder-form").hidden = true;
      ask("", null);
      expect("on the bar", ask("#new-folder", "One"), null);
      expect("in a folder", ask("#new-folder=7", "Two"), 7);
      expect("used once", location.hash, "");
      expect("one that is gone", ask("#new-folder=8", "Three"), null);
      ask("#something", null);
      expect("nothing is renamed yet", !!field(), false);
      ask("#rename-folder=8", null);
      expect("a folder that is gone", !!field(), false);
      ask("#rename-folder=7", null);
      expect("the name of the folder", field().value, "Work");
    "##);
}
