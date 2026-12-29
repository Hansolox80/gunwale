// Puts a page together that was saved with its scripts. It runs inside the sandbox, with no more rights
// than the page itself: what keeps the page away from everything else is the policy that Rust sends
// with it, not this file. This only helps scripts to find their files, and what a sandbox doesn't have.
(function () {
  "use strict";
  var parts = /^(\/[0-9a-f]{64}\/)(https?)\/([^/]+)/.exec(location.pathname);
  var saved = document.getElementById("saved");
  // The engine doesn't keep to the policy for WebRTC, so the browser takes it out of each frame first.
  if (!parts || !saved || "RTCPeerConnection" in window) return;
  var root = location.origin + parts[1];
  var here = parts[2] + "://" + parts[3] + location.pathname.slice(parts[0].length) + location.search;
  var html = JSON.parse(saved.textContent);
  // What the addresses in the page start from. Its `<base>` changes it.
  var base = here;
  var hosts = {};

  // The place here of an address on the internet, or of one that is written without its host.
  function local(address) {
    var url;
    try { url = new URL(address, base); } catch (_) { return address; }
    if (url.href.indexOf(root) === 0 || !/^https?:$/.test(url.protocol)) return address;
    var host = url.origin === location.origin ? parts[2] + "/" + parts[3] : url.protocol.slice(0, -1) + "/" + url.host;
    hosts[host] = true;
    return root + host + url.pathname + url.search + url.hash;
  }

  function styled(text) {
    return text.replace(/url\(\s*(["']?)([^"')]+)\1\s*\)/gi, function (all, quote, address) {
      return /^(data:|#)/i.test(address) ? all : 'url("' + local(address) + '")';
    });
  }

  // Modules name each other as `/x.js` or `https://host/x.js`. This map leads those names to the saved
  // files, as `local` does for the page, and keeps what a map of the page itself says.
  // shortcut: `/x.js` inside a module of a host that the page doesn't name is looked for at the page's
  // own host; list the hosts of all saved files here if real pages need it.
  function modules(page) {
    var map = { imports: {}, scopes: {} };
    map.imports[root] = root;
    map.imports[location.origin + "/"] = root + parts[2] + "/" + parts[3] + "/";
    map.imports["https://"] = root + "https/";
    map.imports["http://"] = root + "http/";
    function add(to, names) {
      Object.keys(names || {}).forEach(function (name) { to[name] = names[name] && local(names[name]); });
    }
    page.querySelectorAll('script[type="importmap" i]').forEach(function (e) {
      e.remove();
      try {
        var own = JSON.parse(e.textContent);
        add(map.imports, own.imports);
        Object.keys(own.scopes || {}).forEach(function (scope) { add(map.scopes[local(scope)] = {}, own.scopes[scope]); });
      } catch (_) { /* the page itself couldn't use it */ }
    });
    delete hosts[parts[2] + "/" + parts[3]];
    Object.keys(hosts).forEach(function (host) {
      var there = map.scopes[root + host + "/"] = map.scopes[root + host + "/"] || {};
      there[root] = root;
      there[location.origin + "/"] = root + host + "/";
    });
    return map;
  }

  function read() {
    var page = new DOMParser().parseFromString(html, "text/html");
    var first = page.querySelector("base[href]");
    if (first) try { base = new URL(first.getAttribute("href"), here).href; } catch (_) { /* as without it */ }
    page.querySelectorAll('base, meta[http-equiv="refresh" i], meta[http-equiv="content-security-policy" i], link[rel~="preconnect" i], ' +
      'link[rel~="dns-prefetch" i], link[rel~="prefetch" i], link[rel~="preload" i], link[rel~="manifest" i], link[rel~="icon" i]')
      .forEach(function (e) { e.remove(); });
    page.querySelectorAll("iframe, frame, embed, object").forEach(function (e) {
      ["src", "srcdoc", "data"].forEach(function (name) { e.removeAttribute(name); });
    });
    page.querySelectorAll("[srcset]").forEach(function (e) { e.removeAttribute("srcset"); });
    // An edited file has another hash than the page says.
    page.querySelectorAll("[integrity]").forEach(function (e) { e.removeAttribute("integrity"); });
    page.querySelectorAll("script[src], img[src], input[src], link[href]").forEach(function (e) {
      var name = e.localName === "link" ? "href" : "src";
      e.setAttribute(name, local(e.getAttribute(name)));
    });
    page.querySelectorAll("style").forEach(function (e) { e.textContent = styled(e.textContent); });
    page.querySelectorAll("[style]").forEach(function (e) { e.setAttribute("style", styled(e.getAttribute("style"))); });
    var map = page.createElement("script");
    map.type = "importmap";
    map.textContent = JSON.stringify(modules(page)).replace(/</g, "\\u003c");
    page.head.prepend(map);
    return (page.compatMode === "BackCompat" ? "" : "<!DOCTYPE html>") + page.documentElement.outerHTML;
  }

  // Files that scripts ask for later.
  function follow(type, name) {
    var own = Object.getOwnPropertyDescriptor(type.prototype, name);
    var set = type.prototype.setAttribute;
    Object.defineProperty(type.prototype, name, {
      configurable: true,
      enumerable: true,
      get: own.get,
      set: function (value) { own.set.call(this, local(String(value))); },
    });
    type.prototype.setAttribute = function (key, value) {
      return set.call(this, key, String(key).toLowerCase() === name ? local(String(value)) : value);
    };
  }

  // A sandbox has no storage, and most scripts stop at the first error. This one lasts until the page closes.
  function storage() {
    var all = new Map();
    return {
      getItem: function (key) { return all.has(String(key)) ? all.get(String(key)) : null; },
      setItem: function (key, value) { all.set(String(key), String(value)); },
      removeItem: function (key) { all.delete(String(key)); },
      clear: function () { all.clear(); },
      key: function (n) { return Array.from(all.keys())[n] || null; },
      get length() { return all.size; },
    };
  }

  function still(name) {
    var own = history[name];
    history[name] = function (state, title) {
      // Another address is refused here. The state alone isn't.
      try { return own.apply(history, arguments); } catch (_) { return own.call(history, state, title); }
    };
  }

  // Links and forms lead out of the page, where nothing is.
  function stay(e) {
    if (e.type === "submit") return e.preventDefault();
    var link = e.target instanceof Element && e.target.closest("a[href], area[href]");
    if (link && !/^\s*(#|javascript:)/i.test(link.getAttribute("href"))) e.preventDefault();
  }

  // After the parser of this page is done: what is written before that is added to it.
  addEventListener("load", function () {
    setTimeout(function () {
      var text = read();
      [[HTMLScriptElement, "src"], [HTMLImageElement, "src"], [HTMLLinkElement, "href"]].forEach(function (one) { follow(one[0], one[1]); });
      ["localStorage", "sessionStorage"].forEach(function (name) {
        Object.defineProperty(window, name, { configurable: true, value: storage() });
      });
      Object.defineProperty(document, "cookie", { configurable: true, get: function () { return ""; }, set: function () {} });
      ["pushState", "replaceState"].forEach(still);
      // Takes away every listener, so ours come after it.
      document.open();
      addEventListener("click", stay);
      addEventListener("submit", stay);
      document.write(text);
      document.close();
    }, 0);
  });
})();
