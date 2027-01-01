
  // The two stores and nothing else. Their own buttons ask the browser through functions that Chrome and Edge
  // have for them: here they come to our box, and the store is told how that ended. It hears only of the
  // extension whose page is open. (Without them the store of Edge calls the browser incompatible; those of
  // the engine, in the store of Chrome, ask in a window of their own.)
  (function () {
    var isEdge = location.origin === "https://microsoftedge.microsoft.com";
    if (!isEdge && location.origin !== "https://chromewebstore.google.com") return;
    var chrome = window.chrome, here = null, waits = {}, listeners = { onInstalled: [], onUninstalled: [] };

    function ask(act, id) {
      id = /^[a-p]{32}$/.test(id) ? id : "";
      send('{"cmd":"storeAsks","act":"' + act + '","id":"' + id + '","token":"' + TOKEN + '"}');
    }
    // Both ways to call them: with a function at the end, and with a promise.
    function wait(name, done, start, read) {
      if (typeof done !== "function") return new Promise(function (resolve) { wait(name, resolve, start, read); });
      (waits[name] = waits[name] || []).push(function (value) { done(read ? read() : value); });
      start();
    }
    function finish(name, value, error) {
      var all = waits[name] || [];
      waits[name] = [];
      if (error) own(chrome.runtime, "lastError", { message: error });
      all.forEach(function (done) { try { done(value); } catch (e) { setTimeout(function () { throw e; }); } });
      if (error) delete chrome.runtime.lastError;
    }
    function last(args) { return args[args.length - 1]; }
    function info() { return { id: here[0], type: "extension", enabled: here[1], name: "", version: "", mayDisable: true, installType: "normal" }; }
    function list() { return here ? [info()] : []; }
    function tell(event, value) { listeners[event].slice().forEach(function (f) { f(value); }); }
    function own(on, name, what) {
      try { Object.defineProperty(on, name, { value: what, configurable: true, enumerable: true, writable: true }); } catch (_) {}
    }
    function event(name) {
      return {
        addListener: function (f) { listeners[name].push(f); },
        removeListener: function (f) { listeners[name] = listeners[name].filter(function (g) { return g !== f; }); },
        hasListener: function (f) { return listeners[name].indexOf(f) >= 0; },
      };
    }

    // How it stands (`id` is empty when it isn't here), and the end of what was asked, if anything.
    Object.defineProperty(window, "{name}", { value: function (what, id, on, yes) {
      if (what === "here" || yes) {
        var before = here;
        here = id ? [id, on] : null;
        if (before && (!here || here[0] !== id)) tell("onUninstalled", before[0]);
        if (here && (!before || before[0] !== id || before[1] !== on)) tell("onInstalled", info());
        finish("list");
      }
      if (what === "add") finish("add", yes ? "" : "user_cancelled");
      else finish(what, undefined, yes ? "" : "The person said no.");
    } });

    var store = chrome.webstorePrivate || {}, management = chrome.management || {};
    function begin(details) {
      return wait("add", last(arguments), function () { ask("add", details && details.id); });
    }
    function complete() {
      var done = last(arguments);
      if (typeof done !== "function") return Promise.resolve();
      done();
    }
    own(store, "beginInstallWithManifest3", begin);
    own(store, "completeInstall", complete);
    own(store, "completeInstallWithCV", complete);
    own(store, "getExtensionStatus", function (id) {
      return wait("list", last(arguments), function () { ask("list", ""); }, function () {
        return !here || here[0] !== id ? "installable" : here[1] ? "enabled" : "disabled";
      });
    });
    if (isEdge) own(store, "isInIncognitoMode", function (done) { done(false); });
    own(management, "getAll", function (done) {
      return wait("list", done, function () { ask("list", ""); }, list);
    });
    own(management, "uninstall", function (id) { return wait("remove", last(arguments), function () { ask("remove", id); }); });
    own(management, "setEnabled", function (id) { return wait("enable", last(arguments), function () { ask("enable", id); }); });
    own(management, "onInstalled", event("onInstalled"));
    own(management, "onUninstalled", event("onUninstalled"));
    own(chrome, "webstorePrivate", store);
    own(chrome, "management", management);
    if (!chrome.runtime) own(chrome, "runtime", {});
  })();
