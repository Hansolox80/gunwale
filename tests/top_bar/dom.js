// A page just real enough to run the scripts of the top bar without a window: elements with
// values, focus and events, a clock the tests move by hand, and the messages sent to Rust.
var window = this;
var sent = [];
var timers = [];
var now = 0;
var clipboard = "";

function Target() { this.listeners = {}; }
Target.prototype.addEventListener = function (type, fn, options) {
  (this.listeners[type] = this.listeners[type] || []).push({ fn: fn, capture: options === true });
};
Target.prototype.removeEventListener = function (type, fn) {
  this.listeners[type] = (this.listeners[type] || []).filter(function (l) { return l.fn !== fn; });
};

function fire(target, type, init) {
  var e = Object.assign({ type: type, target: target, prevented: false, stopped: false, isTrusted: true }, init);
  e.preventDefault = function () { e.prevented = true; };
  e.stopPropagation = e.stopImmediatePropagation = function () { e.stopped = true; };
  var path = target === window ? [] : target === document ? [document] : [target, document];
  function call(node, capture) {
    var list = (node === window ? win : node).listeners[type] || [];
    list.slice().forEach(function (l) { if (!e.stopped && (capture === null || l.capture === capture)) l.fn.call(node, e); });
  }
  call(window, path.length ? true : null);
  if (path.length === 2) call(document, true);
  // These two stay with their element.
  var bubbles = type !== "focus" && type !== "blur";
  path.forEach(function (node, i) { if (!i || bubbles) call(node, i === 0 ? null : false); });
  if (path.length && bubbles) call(window, false);
  return e;
}

function Element(tag, id) {
  Target.call(this);
  this.tagName = tag.toUpperCase();
  this.id = id || "";
  this.nodeType = 1;
  this.children = [];
  this.attrs = {};
  this.dataset = {};
  this.hidden = false;
  this.disabled = false;
  this.type = "text";
  this.maxLength = -1;
  this.textContent = "";
  this.className = "";
  this.scrollLeft = this.scrollTop = 0;
  this._value = "";
  this.selectionStart = this.selectionEnd = 0;
  var vars = {};
  this.style = {
    setProperty: function (k, v) { vars[k] = v; },
    removeProperty: function (k) { delete vars[k]; },
    getPropertyValue: function (k) { return vars[k] || ""; },
  };
  var set = new Set();
  this.classList = {
    add: function (c) { set.add(c); },
    remove: function (c) { set.delete(c); },
    contains: function (c) { return set.has(c); },
    toggle: function (c, on) {
      if (on === undefined) on = !set.has(c);
      if (on) set.add(c); else set.delete(c);
      return on;
    },
  };
}
Element.prototype = Object.create(Target.prototype);
Object.assign(Element.prototype, {
  setAttribute: function (k, v) { this.attrs[k] = String(v); },
  getAttribute: function (k) { return k in this.attrs ? this.attrs[k] : null; },
  removeAttribute: function (k) { delete this.attrs[k]; },
  // Only what the scripts ask for: everything with a `title`, a `data-tip` or a class, and names of elements.
  querySelectorAll: function (q) {
    var out = [];
    this.children.forEach(function (c) {
      var has = q.split(/, */).some(function (q) {
        return q === "[title]" ? c.title : q === "[data-tip]" ? "tip" in (c.dataset || {})
          : q[0] === "." ? (" " + c.className + " ").indexOf(" " + q.slice(1) + " ") >= 0 || (!!c.classList && c.classList.contains(q.slice(1))) : c.tagName === q.toUpperCase();
      });
      if (has) out.push(c);
      if (c.querySelectorAll) out = out.concat(c.querySelectorAll(q));
    });
    return out;
  },
  hasAttribute: function (k) { return k in this.attrs; },
  appendChild: function (c) { return this.insertBefore(c, null); },
  append: function () { for (var i = 0; i < arguments.length; i++) this.appendChild(arguments[i]); },
  insertBefore: function (c, before) {
    if (c.tagName === "FRAGMENT") {
      c.children.slice().forEach(function (child) { this.insertBefore(child, before); }, this);
      return c;
    }
    if (c.remove) c.remove();
    var at = before ? this.children.indexOf(before) : -1;
    this.children.splice(at < 0 ? this.children.length : at, 0, c);
    c.parentNode = this;
    return c;
  },
  before: function (c) { this.parentNode.insertBefore(c, this); },
  after: function (c) {
    var all = this.parentNode.children;
    this.parentNode.insertBefore(c, all[all.indexOf(this) + 1] || null);
  },
  replaceChildren: function () { this.children = []; this.append.apply(this, arguments); },
  insertAdjacentElement: function (where, el) { ids[el.id] = el; return el; },
  remove: function () {
    var p = this.parentNode;
    if (p) p.children = p.children.filter(function (c) { return c !== this; }, this);
    this.parentNode = null;
  },
  contains: function (el) {
    return el === this || this.children.some(function (c) { return c.contains && c.contains(el); });
  },
  closest: function () { return null; },
  matches: function (q) { return q === ":hover" && document.hovered === this; },
  querySelector: function (q) { return (this.found = this.found || {})[q] || (this.found[q] = new Element("div")); },
  getClientRects: function () { return this.hidden ? [] : [this.getBoundingClientRect()]; },
  getBoundingClientRect: function () { return { left: 0, top: 0, right: 100, bottom: 30, width: 100, height: 30 }; },
  scrollIntoView: function () {},
  setPointerCapture: function () {},
  focus: function () {
    var old = document.activeElement;
    if (old === this) return;
    document.activeElement = this;
    if (old !== document.body && document.focused) fire(old, "blur");
    if (document.focused) { fire(this, "focus"); fire(this, "focusin"); }
  },
  click: function () {
    if (this.disabled) return;
    if (this.type === "checkbox") { this.checked = !this.checked; fire(this, "change"); }
    fire(this, "click");
  },
  blur: function () {
    if (document.activeElement !== this) return;
    document.activeElement = document.body;
    if (document.focused) fire(this, "blur");
  },
  select: function () { this.setSelectionRange(0, this._value.length); },
  setSelectionRange: function (a, b) { this.selectionStart = a; this.selectionEnd = b; },
});
["firstElementChild", "firstChild"].forEach(function (k) {
  Object.defineProperty(Element.prototype, k, { get: function () { return this.children[0] || null; } });
});
["nextSibling", "nextElementSibling"].forEach(function (k) {
  Object.defineProperty(Element.prototype, k, {
    get: function () {
      var list = this.parentNode ? this.parentNode.children : [];
      return list[list.indexOf(this) + 1] || null;
    },
  });
});
Object.defineProperty(Element.prototype, "title", {
  get: function () { return this.attrs.title || ""; },
  set: function (v) { this.attrs.title = String(v); if (observer) observer([{ type: "attributes", target: this }]); },
});
// Markup becomes its outermost elements, without their contents.
Object.defineProperty(Element.prototype, "innerHTML", {
  get: function () { return this.markup || ""; },
  set: function (html) {
    var depth = 0, tags = /<(\/?)([a-z]+)[^>]*?(\/?)>/gi, tag;
    this.markup = String(html);
    this.replaceChildren();
    while ((tag = tags.exec(this.markup))) {
      if (tag[1]) { depth--; continue; }
      if (!depth) this.appendChild(new Element(tag[2]));
      if (!tag[3]) depth++;
    }
  },
});
Object.defineProperty(Element.prototype, "textContent", {
  get: function () { return this.words; },
  set: function (text) { this.children = []; this.words = String(text); },
});
// The one observer the top bar has, told at once.
var observer = null;
var watchers = [];
window.ResizeObserver = function (fn) { watchers.push(fn); this.observe = function () {}; };
window.resized = function () { watchers.forEach(function (fn) { fn([]); }); };
window.MutationObserver = function (fn) {
  this.observe = function () { observer = fn; };
  this.disconnect = function () { observer = null; };
};
Object.defineProperty(Element.prototype, "parentElement", { get: function () { return this.parentNode || null; } });
Object.defineProperty(Element.prototype, "value", {
  get: function () { return this._value; },
  set: function (v) { this._value = String(v); this.setSelectionRange(this._value.length, this._value.length); },
});
Object.defineProperty(Element.prototype, "selected", {
  get: function () { return this._value.slice(this.selectionStart, this.selectionEnd); },
});

var win = new Target();
window.addEventListener = win.addEventListener.bind(win);
window.removeEventListener = win.removeEventListener.bind(win);

var document = new Target();
var ids = {};
Object.assign(document, {
  readyState: "complete",
  focused: true,
  hovered: null,
  hidden: false,
  documentElement: new Element("html"),
  body: new Element("body"),
  hasFocus: function () { return document.focused; },
  createElement: function (tag) { return new Element(tag); },
  createElementNS: function (ns, tag) { return new Element(tag); },
  createDocumentFragment: function () { return new Element("fragment"); },
  createTextNode: function (text) { var n = new Element("#text"); n.textContent = text; return n; },
  getElementById: function (id) {
    if (!(id in ids)) ids[id] = new Element(FIELDS[id] ? "input" : "div", id);
    if (FIELDS[id]) ids[id].maxLength = FIELDS[id];
    return ids[id];
  },
  querySelector: function (q) { return document.body.querySelector(q); },
  querySelectorAll: function (q) {
    var page = new Element("page");
    page.children = Object.keys(ids).map(function (id) { return ids[id]; });
    return Array.from(new Set(page.querySelectorAll(q)));
  },
  execCommand: function (name, ui, text) { insert(document.activeElement, text); return true; },
});
document.activeElement = document.body;

window.setTimeout = function (fn, ms) { timers.push({ id: timers.length + 1, at: now + (ms || 0), fn: fn }); return timers.length; };
window.clearTimeout = function (id) { if (id && timers[id - 1]) timers[id - 1].fn = null; };
window.setInterval = function () { return 0; };
window.clearInterval = function () {};
window.requestAnimationFrame = function (fn) { return setTimeout(fn, 16); };
window.cancelAnimationFrame = clearTimeout;
window.matchMedia = function () { return { matches: false, addEventListener: function () {} }; };
window.getComputedStyle = function () { return { colorScheme: "dark", getPropertyValue: function () { return ""; } }; };
window.navigator = { platform: "Linux" };
window.CSS = { supports: function () { return false; } };
window.Image = function () { return new Element("img"); };
window.innerWidth = 1280;
window.innerHeight = 800;
window.ipc = { postMessage: function (body) { sent.push(JSON.parse(body)); } };

// ---- What a person does ----

function wait(ms) {
  var end = now + ms;
  for (;;) {
    var next = timers.filter(function (t) { return t.fn && t.at <= end; }).sort(function (a, b) { return a.at - b.at; })[0];
    if (!next) break;
    now = Math.max(now, next.at);
    var fn = next.fn;
    next.fn = null;
    fn();
  }
  now = end;
}

// Text goes over the selection, or where the caret is.
function insert(el, text, how) {
  var at = el.selectionStart;
  el._value = el._value.slice(0, at) + text + el._value.slice(el.selectionEnd);
  el.setSelectionRange(at + text.length, at + text.length);
  fire(el, "input", { inputType: how || "insertText" });
}
function type(text) {
  for (var i = 0; i < text.length; i++) insert(document.activeElement, text[i]);
}
function erase() {
  document.activeElement.select();
  insert(document.activeElement, "", "deleteContentBackward");
}
function backspace() {
  var el = document.activeElement;
  if (press("Backspace").prevented) return;
  if (el.selectionStart === el.selectionEnd) el.selectionStart = Math.max(0, el.selectionStart - 1);
  insert(el, "", "deleteContentBackward");
}
function press(key, mods) {
  return fire(document.activeElement, "keydown", Object.assign({ key: key, code: "" }, mods));
}
function paste(text) {
  var e = fire(document.activeElement, "paste", { clipboardData: { getData: function () { return text; } } });
  if (!e.prevented) insert(document.activeElement, text, "insertFromPaste");
}
// The window, or this web view, loses and gets the keyboard; the focused element stays.
function leave() {
  fire(document.activeElement, "blur");
  document.focused = false;
  fire(win, "blur");
}
function enter() {
  document.focused = true;
  if (document.activeElement !== document.body) fire(document.activeElement, "focus");
  fire(win, "focus");
}
function messages(cmd) {
  return sent.filter(function (m) { return m.cmd === cmd; });
}
function same(got, want, what) {
  if (JSON.stringify(got) !== JSON.stringify(want)) {
    throw new Error(what + ": got " + JSON.stringify(got) + ", want " + JSON.stringify(want));
  }
}
