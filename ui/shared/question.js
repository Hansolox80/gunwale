// One question and its answers. The overlay asks this way for a site (a right, a message, a sign-in)
// and for the browser itself, our pages before something is deleted. Whoever asks gives the texts;
// what has the keyboard, what Tab, Enter and Escape do, and what a screen reader says is decided here.
(function () {
  "use strict";

  var MB = window.MB;

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  }

  // Fills `box` and returns { buttons, focus }.
  //   title, and glyph: a node before it
  //   content: texts, a paragraph each, and nodes
  //   ack: a box to tick, word: something to type, before the last answer can be given
  //   answers: [{ label, kind, run, first }]. The one with `first`, else the one at the start, has the
  //     keyboard, so it is one that does no harm. Fields come before it: `focus`, or the word to type.
  MB.question = function (box, q) {
    var body = el("div", "body"), row = el("div", "actions");
    var ack = null, word = null, about = [];

    (q.content || []).forEach(function (part) {
      body.appendChild(typeof part === "string" ? el("p", "note", part) : part);
    });
    Array.prototype.forEach.call(body.querySelectorAll("p, ul"), function (p, i) {
      p.id = p.id || "question-text-" + i;
      about.push(p.id);
    });
    if (q.ack) {
      ack = el("input", "check");
      ack.type = "checkbox";
      ack.addEventListener("change", check);
      var tick = el("label", "check-row");
      tick.append(ack, el("span", "", q.ack));
      body.appendChild(tick);
    }
    if (q.word) {
      word = el("input", "field");
      word.type = "text";
      word.spellcheck = false;
      word.setAttribute("autocomplete", "off");
      word.addEventListener("input", check);
      word.addEventListener("keydown", function (e) {
        if (e.key === "Enter" && !e.repeat) last().click();
      });
      var typed = el("label", "field-label", MB.t("modal.typeToConfirm", { word: q.word }));
      typed.appendChild(word);
      body.appendChild(typed);
    }

    var first = null;
    var buttons = q.answers.map(function (answer) {
      var b = el("button", "btn " + (answer.kind || ""), answer.label);
      b.type = "button";
      b.addEventListener("click", MB.single(answer.run));
      if (answer.first) first = b;
      row.appendChild(b);
      return b;
    });
    function last() { return buttons[buttons.length - 1]; }
    function check() {
      last().disabled = (ack && !ack.checked) || (word && word.value.trim() !== q.word) || false;
    }
    if (ack || word) check();
    body.appendChild(row);

    var head = el("div", "head"), title = el("h2", "title", q.title);
    title.id = "question-title";
    if (q.glyph) head.appendChild(q.glyph);
    head.appendChild(title);
    box.append(head, body);
    box.setAttribute("role", "alertdialog");
    box.setAttribute("aria-labelledby", title.id);
    if (about.length) box.setAttribute("aria-describedby", about.join(" "));
    return { buttons: buttons, focus: q.focus || word || first || buttons[0] };
  };

  // WebKit on Linux has no name for the key when Shift is held.
  MB.isTab = function (e) { return e.key === "Tab" || e.code === "Tab"; };

  // Tab and Shift+Tab go around in `box`. For its keydown events.
  MB.keepTabIn = function (box, e) {
    if (!MB.isTab(e) || e.ctrlKey || e.metaKey || e.altKey) return;
    var stops = Array.prototype.filter.call(box.querySelectorAll("button, input, textarea, a[href], [tabindex='0']"), function (node) {
      return !node.disabled && node.getClientRects().length;
    });
    if (!stops.length) return e.preventDefault();
    var end = e.shiftKey ? stops[0] : stops[stops.length - 1];
    if (document.activeElement !== end && box.contains(document.activeElement)) return;
    e.preventDefault();
    (e.shiftKey ? stops[stops.length - 1] : stops[0]).focus();
  };

  var open = null; // the dialog of this page

  // The question in the middle of one of our pages. `no`: after Escape, a click beside it and the first
  // answer. `stays`: nothing closes it while this says so. An answer with `stays` leaves it open.
  MB.dialog = function (q) {
    if (open) open.close();
    var before = document.activeElement;
    var back = el("div", "modal-backdrop mb-fade-enter"), box = el("div", "modal mb-modal-enter");
    if (q.cls) box.classList.add(q.cls);
    var me = { box: box, close: close, buttons: [] };

    function close() {
      if (open !== me) return;
      open = null;
      document.removeEventListener("keydown", key, true);
      back.remove();
      if (before && before.isConnected) before.focus();
    }
    function no() {
      if (q.stays && q.stays()) return;
      close();
      if (q.no) q.no();
    }
    function key(e) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        no();
      } else MB.keepTabIn(box, e);
    }

    var answers = q.answers.map(function (answer, i) {
      return Object.assign({}, answer, {
        run: i === 0 && !answer.run ? no : answer.stays ? answer.run : function () {
          close();
          answer.run();
        },
      });
    });
    var made = MB.question(box, Object.assign({}, q, { answers: answers }));
    me.buttons = made.buttons;
    box.setAttribute("aria-modal", "true");
    back.appendChild(box);
    back.addEventListener("mousedown", function (e) {
      if (e.target !== back) return;
      e.preventDefault(); // the focus stays in the dialog
      // Not with the second press of a double click, which opened it.
      if (e.detail < 2) no();
    });
    document.addEventListener("keydown", key, true);
    document.body.appendChild(back);
    open = me;
    made.focus.focus();
    return me;
  };

  MB.dialogOpen = function () { return !!open; };
  MB.closeDialog = function () { if (open) open.close(); };

  // "Delete this?" with what it does. `safe`: nothing is lost by it. `extra`: a node after the text.
  MB.confirm = function (q) {
    var content = q.desc ? [q.desc] : [];
    if (q.items && q.items.length) {
      var list = el("ul", "items");
      q.items.forEach(function (text) { list.appendChild(el("li", "", text)); });
      content.push(list);
    }
    if (q.extra) content.push(q.extra);
    return MB.dialog({
      title: q.title, content: content, ack: q.ack, word: q.word, cls: q.extra && "wide", no: q.onCancel,
      answers: [
        { label: MB.t("modal.cancel") },
        { label: q.confirmLabel, kind: q.safe ? "primary" : "confirm", run: q.onConfirm },
      ],
    });
  };
})();
