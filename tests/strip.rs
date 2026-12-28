//! Where a dragged tab goes in the strip (`ui/chrome/strip.js`), run by WebKit's script engine. The script
//! is the same on every system.
#![cfg(target_os = "linux")]

use javascriptcore::{Context, ContextExt, ExceptionExt};

/// `strip` lays out a strip from a word for each item: `a` is a tab, `P` a pinned one, `[g` the name of a
/// group, `(g` that of a closed one, `a:g` a tab in it and `-a:g` one that the closed group hides.
/// `lift` takes a tab out of it and returns what strip.js wants, and `drop` says where the tab would go
/// when it is moved by some pixels: its new place among all tabs, and its group.
const HELPERS: &str = r#"
    var S = window.mbStrip, GAP = 2;
    function strip(words, wide) {
        var at = 8, all = [], tabs = [], ids = 0;
        words.split(" ").forEach(function (word) {
            var hidden = word[0] === "-", name = hidden ? word.slice(1) : word;
            if (name[0] === "[" || name[0] === "(") {
                var chip = { kind: "chip", id: null, group: name[1], pinned: false, collapsed: name[0] === "(" };
                all.push(Object.assign(chip, { start: at + 4, size: 50 }));
                at += 54 + GAP;
                return;
            }
            var tab = { id: name, groupId: name[2] || null, pinned: /[A-Z]/.test(name[0]) };
            tabs.push(tab);
            if (hidden) return;
            var size = tab.pinned ? 38 : wide || 200;
            var item = { kind: "tab", id: name, group: tab.groupId, pinned: tab.pinned, collapsed: false };
            all.push(Object.assign(item, { start: at, size: size }));
            at += size + GAP;
        });
        return { all: all, tabs: tabs };
    }
    function lift(s, id) {
        var own = s.all.find(function (i) { return i.id === id; }), passed = false, items = [];
        s.all.forEach(function (i) {
            if (i === own) passed = true;
            else items.push(Object.assign({}, i, { start: i.start - (passed ? own.size + GAP : 0) }));
        });
        return { own: own, items: items };
    }
    function drop(s, id, by) {
        var up = lift(s, id), own = up.own;
        var moving = { size: own.size, gap: GAP, pinned: own.pinned, group: own.group };
        moving.lead = S.clamp(up.items, moving, own.start + by);
        var place = S.place(up.items, moving);
        if (place.join) return "on " + place.join;
        return S.indexOf(s.tabs, up.items, place.slot, id) + (place.group ? ":" + place.group : "");
    }
    function same(got, wanted, what) {
        if (String(got) !== String(wanted)) throw new Error(what + ": got " + got + ", want " + wanted);
    }
    function rnd(n) { seed = (seed * 1103515245 + 12345) % 2147483648; return Math.floor(seed / 65536) % n; }
    var seed = 7;
    // Any strip with some of everything.
    function any() {
        var words = [], letters = "abcdefghijkl".split("");
        for (var p = rnd(3); p > 0; p--) words.push(letters.shift().toUpperCase());
        for (var blocks = 1 + rnd(4), g = 0; blocks > 0 && letters.length > 3; blocks--) {
            var kind = rnd(4), name = "xyzw"[g];
            if (kind < 2) { words.push(letters.shift()); continue; }
            g++;
            words.push((kind === 2 ? "[" : "(") + name);
            // Of a closed group the tab on the screen shows.
            var shown = kind === 3 && rnd(3) === 0;
            for (var n = 1 + rnd(3); n > 0; n--) {
                words.push((kind === 2 || shown && n === 1 ? "" : "-") + letters.shift() + ":" + name);
            }
        }
        words.push(letters.shift());
        return strip(words.join(" "), 60 + rnd(180));
    }
"#;

fn run(scenario: &str) {
    let context = Context::new();
    for (name, code) in [
        ("setup", "var window = this;"),
        ("strip.js", include_str!("../ui/chrome/strip.js")),
        ("helpers", HELPERS),
        ("scenario", scenario),
    ] {
        let _ = context.evaluate_with_source_uri(code, name, 1);
        if let Some(e) = context.exception() {
            panic!("{name}:{}: {}", e.line_number(), e.message().unwrap_or_default());
        }
    }
}

#[test]
fn a_neighbour_gives_way_when_its_middle_is_passed() {
    run(r#"
        var s = strip("a b c d");
        same(drop(s, "b", 0), 1, "not moved");
        same(drop(s, "b", 99), 1, "not yet over the middle of c");
        same(drop(s, "b", 104), 2, "past it");
        same(drop(s, "b", 5000), 3, "never beyond the last one");
        same(drop(s, "b", -99), 1, "not yet");
        same(drop(s, "b", -104), 0, "past the middle of a");
        same(drop(s, "b", -5000), 0, "never before the first one");
    "#);
}

#[test]
fn pinned_tabs_stay_together_in_front() {
    run(r#"
        var s = strip("P Q a b");
        same(drop(s, "a", -5000), 2, "a tab never goes between them");
        same(drop(s, "P", 5000), 1, "and none of them leaves");
        same(drop(s, "Q", -5000), 0, "they change places among themselves");
    "#);
}

#[test]
fn a_tab_goes_into_a_group_and_out_of_it() {
    run(r#"
        var s = strip("a [x b:x c:x d");
        same(drop(s, "a", 60), "0:x", "past the name: the first of the group");
        same(drop(s, "a", 180), "1:x", "between its tabs");
        same(drop(s, "a", 390), "2:x", "at its end, still over the last one");
        same(drop(s, "a", 460), "2", "at the same place and out of it");
        same(drop(s, "d", -60), "3:x", "from behind into its last place");
        same(drop(s, "d", -20), "3", "that takes more than a trembling hand");
        same(drop(s, "c:x", 20), "2:x", "and leaving it does too");
        same(drop(s, "c:x", 60), "2", "now it is out, before d");
        same(drop(s, "b:x", -80), "1", "out at the front");
        // The only one of its group.
        var one = strip("[x b:x a");
        same(drop(one, "b:x", 10), "0:x", "it keeps its group");
        same(drop(one, "b:x", -70), "0", "until it leaves it");
    "#);
}

#[test]
fn a_closed_group_is_one_thing() {
    run(r#"
        var s = strip("a (x -b:x -c:x d");
        same(drop(s, "a", 0), "0", "picked up in front of it");
        same(drop(s, "a", 30), "on x", "its edge in the middle of the name: into the group");
        same(drop(s, "a", 60), "2", "past all of its tabs, and not among them");
        same(drop(s, "d", 0), "3", "picked up behind it");
        same(drop(s, "d", -30), "on x", "the same from the other side");
        same(drop(s, "d", -60), "1", "in front of it");
        // What is on the screen shows, though its group is closed.
        var open = strip("a (x -b:x c:x d");
        same(drop(open, "c:x", 5), "2:x", "it stays in its place");
        same(drop(open, "d", -20), "3", "behind it, outside");
    "#);
}

#[test]
fn nothing_jumps_whatever_the_strip() {
    run(r#"
        for (var round = 0; round < 1500; round++) {
            var s = any();
            var shown = s.all.filter(function (i) { return i.kind === "tab"; });
            var tab = shown[rnd(shown.length)], home = s.tabs.map(function (t) { return t.id; }).indexOf(tab.id);
            var said = JSON.stringify([s.all.map(function (i) { return i.id || i.group; }), tab.id]);
            var closed = s.all.some(function (i) { return i.collapsed; });
            same(drop(s, tab.id, 0), home + (tab.group ? ":" + tab.group : ""), "picked up and put down " + said);
            // From one end to the other it passes each place once, and never turns back.
            var last = -1, up = lift(s, tab.id);
            for (var by = -3000; by <= 3000; by += 5) {
                var own = up.own, moving = { size: own.size, gap: GAP, pinned: own.pinned, group: own.group };
                moving.lead = S.clamp(up.items, moving, own.start + by);
                var place = S.place(up.items, moving), slot = place.slot;
                if (slot < last) throw new Error("it turned back at " + by + " " + said);
                if (place.join === null && slot - last > 1 && last >= 0 && !closed) {
                    throw new Error("it left out a place at " + by + " " + said);
                }
                last = slot;
                var index = S.indexOf(s.tabs, up.items, slot, tab.id);
                if (index < 0 || index >= s.tabs.length) throw new Error("no such place " + index + " " + said);
                // A group stays in one piece, and pinned tabs in front.
                if (place.join !== null) continue;
                var after = s.tabs.filter(function (t) { return t.id !== tab.id; });
                after = after.map(function (t) { return t.pinned ? "!" : t.groupId || "-"; });
                after.splice(index, 0, own.pinned ? "!" : place.group || "-");
                after = after.filter(function (g, i) { return g === "-" || g !== after[i - 1]; });
                after = after.filter(function (g) { return g !== "-"; });
                if (new Set(after).size !== after.length || after.indexOf("!") > 0) {
                    throw new Error("torn apart: " + after + " at " + by + " " + said);
                }
            }
        }
    "#);
}
