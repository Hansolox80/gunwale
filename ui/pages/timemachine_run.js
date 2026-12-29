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

  // The place here of an address on the internet, or of one that is written without its host.
  function local(address, base) {
    var url;
    try { url = new URL(address, base); } catch (_) { return address; }
    if (url.href.indexOf(root) === 0 || !/^https?:$/.test(url.protocol)) return address;
    var host = url.origin === location.origin ? parts[2] + "/" + parts[3] : url.protocol.slice(0, -1) + "/" + url.host;
    return root + host + url.pathname + url.search + url.hash;
  }

  function styled(text, base) {
    return text.replace(/url\(\s*(["']?)([^"')]+)\1\s*\)/gi, function (all, quote, address) {
      return /^(data:|#)/i.test(address) ? all : 'url("' + local(address, base) + '")';
    });
  }

  function read() {
    var page = new DOMParser().parseFromString(html, "text/html");
    var first = page.querySelector("base[href]");
    var base = here;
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
      e.setAttribute(name, local(e.getAttribute(name), base));
    });
    page.querySelectorAll("style").forEach(function (e) { e.textContent = styled(e.textContent, base); });
    page.querySelectorAll("[style]").forEach(function (e) { e.setAttribute("style", styled(e.getAttribute("style"), base)); });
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
      set: function (value) { own.set.call(this, local(String(value), document.baseURI)); },
    });
    type.prototype.setAttribute = function (key, value) {
      return set.call(this, key, String(key).toLowerCase() === name ? local(String(value), document.baseURI) : value);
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
