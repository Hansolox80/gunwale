// What the engine has no answer for, because it knows no window with tabs: the page on the screen, and
// new tabs. And what it would ask the person in a window of its own: more rights. Runs before the scripts
// of the extension, in its background part and in its pages.
//
// `{mark}` is a random name that only this extension and the browser know. The browser is asked with the
// address `{mark}.html#<what>` of a new tab, so it knows who asks: a website can't. `what` is `+` or `-` and
// an address (`Extensions::asked` has the others).
(function () {
  "use strict";
  var MARK = "{mark}";
  var c = self.chrome;
  if (!c || !c.runtime || !c.runtime.id || !c.tabs || self[MARK]) return;
  Object.defineProperty(self, MARK, { value: click });
  var PAGE = c.runtime.getURL(MARK + ".html");
  // The browser gives this name to the panel under the button, with a "-" when the page behind it is a new
  // tab or one of its own: the engine would name the page that was there before. With a "^" it is the side
  // panel, which the browser draws.
  var alone = self.name === MARK + "-", side = self.name === MARK + "^", panel = alone || side || self.name === MARK;
  var used = 0;
  var NEW_TAB = { id: -1, windowId: -1, index: 0, active: true, highlighted: true, pinned: false, incognito: false,
    status: "complete", url: "chrome://newtab/", title: "" };
  var query = c.tabs.query.bind(c.tabs), create = c.tabs.create.bind(c.tabs);

  // As the functions of the engine: with a promise, or with a function at the end.
  function replace(owner, name, work) {
    if (!owner || !owner[name]) return;
    owner[name] = function () {
      var args = [].slice.call(arguments);
      var done = typeof args[args.length - 1] === "function" ? args.pop() : null;
      var answer = work.apply(null, args);
      if (!done) return answer;
      answer.then(done, function () { done(); });
    };
  }

  function tell(note) {
    var message = {};
    message[MARK] = note;
    return c.runtime.sendMessage(message).catch(function () {});
  }

  // The panel is a window of its own for the engine, and gets the keyboard. `front`: the page behind it,
  // which still has it now.
  var windows = null;
  function ownPage(tab) { return (tab.url || "").indexOf(c.runtime.getURL("")) === 0; }
  if (panel) {
    windows = Promise.all([c.tabs.getCurrent(), query({ active: true, lastFocusedWindow: true })]).then(function (found) {
      var own = found[0] && found[0].windowId, front = alone ? NEW_TAB : found[1][0];
      // The side panel can open while the keyboard is in it, or in the panel that asked for it. Neither is
      // the page in front: the browser gives that one the keyboard, and it is heard of below.
      if (side && front && (front.windowId === own || ownPage(front))) front = undefined;
      return { own: own, front: front };
    });
    windows.then(function (both) { if (!side || both.front) tell({ windows: both }); });
    // Pages lay themselves out in another way in a tab, which this is for the engine.
    replace(c.tabs, "getCurrent", function () { return Promise.resolve(); });
    var views = c.extension && c.extension.getViews;
    // The side panel stays while other pages come to the front, and the engine only says which window has
    // the keyboard.
    if (side && c.windows.onFocusChanged) c.windows.onFocusChanged.addListener(function (id) {
      windows.then(function (both) {
        if (id < 0 || id === both.own) return;
        return query({ active: true, windowId: id }).then(function (tabs) {
          var tab = tabs[0];
          if (!tab || ownPage(tab)) return;
          both.front = tab;
          // The background part asks with the keyboard here too.
          tell({ windows: both });
          var activated = c.tabs.onActivated;
          if (activated && activated.dispatch) activated.dispatch({ tabId: tab.id, windowId: id });
        });
      }).catch(function () {});
    });
    if (views && !side) c.extension.getViews = function (info) { return info && info.type === "popup" ? [self] : views.call(c.extension, info); };
  } else {
    c.runtime.onMessage.addListener(function (message) {
      var note = message && message[MARK];
      if (!note) return;
      windows = Promise.resolve(note.windows);
      var action = c.action || c.browserAction || c.pageAction;
      if (note.click || note.command) used = Date.now();
      var click = function () { if (action) action.onClicked.dispatch(note.windows.front); };
      var behavior = note.click && c.sidePanel && c.sidePanel.getPanelBehavior;
      if (behavior) {
        c.sidePanel.getPanelBehavior().then(function (how) {
          if (!how.openPanelOnActionClick) return click();
          return openSide(null, true);
        }).catch(click);
      } else if (note.click) {
        click();
      }
      if (note.command && c.commands) c.commands.onCommand.dispatch(note.command, note.windows.front);
    });
  }

  // The browser calls it in `{mark}.html`: the button of an extension without a panel was used, or the keys
  // of one of its commands. The engine runs none of those by itself.
  function click(command) {
    windows.then(function (both) {
      tell({ windows: both, click: !command, command: command }).then(function () { self.close(); });
    });
  }

  function send(what) { return create({ url: PAGE + "#" + encodeURIComponent(what) }); }

  // Questions to the person, by number. The browser calls `no` in every part of the extension. After a
  // "yes" it starts the extension again with the new right, so nobody is left to wait for that.
  var asked = {};
  function ask(what, request) {
    var n = Math.random().toString(36).slice(2);
    return new Promise(function (resolve) {
      asked[n] = resolve;
      send(what + JSON.stringify(Object.assign({}, request, { n: n })));
    });
  }
  click.no = function (n) {
    if (asked[n]) asked[n](false);
    delete asked[n];
  };

  function refuse(why) { return Promise.reject(new Error(why)); }

  replace(c.permissions, "request", function (info) {
    // The engine wants this as well: no question out of nowhere.
    var used = self.navigator.userActivation;
    if (used && !used.isActive) return refuse("This function must be called during a user gesture");
    var wants = { permissions: (info && info.permissions) || [], origins: (info && info.origins) || [] };
    return c.permissions.contains(wants).then(function (has) { return has || ask("?", wants); });
  });
  // For the engine it has from the start what the person allowed: the browser takes that back.
  var remove = c.permissions && c.permissions.remove.bind(c.permissions);
  replace(c.permissions, "remove", function (info) {
    return remove(info).catch(function () {
      send("!" + JSON.stringify(info));
      return false;
    });
  });
  // The engine remembers what it had once, also after the person took it back. Whatever the manifest
  // doesn't give is not on the list of the browser.
  if (c.permissions) c.permissions.getAll().then(function (has) {
    var m = c.runtime.getManifest(), gives = [].concat(m.permissions || [], m.host_permissions || []);
    (m.content_scripts || []).forEach(function (script) { gives = gives.concat(script.matches || []); });
    function over(name) { return gives.indexOf(name) < 0; }
    has.permissions.filter(over).forEach(function (name) { remove({ permissions: [name] }).catch(function () {}); });
    has.origins.filter(over).forEach(function (site) { remove({ origins: [site] }).catch(function () {}); });
  });
  // The list of the browser says which there are.
  var own = c.runtime.id, others = "Extensions can't change each other in this browser";
  replace(c.management, "uninstallSelf", function () { return ask("x", {}).then(function () {}); });
  replace(c.management, "uninstall", function (id) { return id === own ? ask("x", {}).then(function () {}) : refuse(others); });
  replace(c.management, "setEnabled", function () { return refuse(others); });

  // The number on the button. The engine keeps it and draws none: the browser is told what the button of the
  // page in front has, at most a few times a second, and only once the extension has set one.
  var action = c.action || c.browserAction;
  if (action && action.getBadgeText) {
    var sent = "", soon = 0, watching = false;
    var read = action.getBadgeText.bind(action), colorOf = action.getBadgeBackgroundColor.bind(action);
    var report = function () {
      soon = 0;
      query({ active: true, lastFocusedWindow: true }).then(function (tabs) {
        var tab = tabs[0];
        // A page of its own, such as its panel, says nothing about the page behind.
        if (!tab || (tab.url && tab.url.indexOf(c.runtime.getURL("")) === 0)) return;
        return Promise.all([read({ tabId: tab.id }), colorOf({ tabId: tab.id })]).then(function (found) {
          // The count of blocked requests that the engine makes itself is not given out.
          var text = found[0].indexOf("<<") === 0 ? "" : found[0].slice(0, 4);
          var note = JSON.stringify({ t: text, c: text ? found[1] : [] });
          if (note === sent) return;
          sent = note;
          send("*" + note);
        });
      }).catch(function () {});
    };
    var later = function () {
      if (!soon) soon = setTimeout(report, 200);
      // Another tab may have another number.
      if (!watching && c.windows.onFocusChanged) {
        watching = true;
        c.windows.onFocusChanged.addListener(function () { later(); });
      }
    };
    ["setBadgeText", "setBadgeBackgroundColor"].forEach(function (name) {
      var set = action[name] && action[name].bind(action);
      replace(action, name, function (info) {
        return set(info).then(function (answer) { later(); return answer; });
      });
    });
  }

  // The engine has the functions of a side panel and draws none: the browser draws one.
  function openSide(info, toggle) {
    return c.sidePanel.getOptions(info && info.tabId ? { tabId: info.tabId } : {}).then(function (options) {
      if (options.enabled === false || !options.path) return refuse("No side panel");
      send("^" + (toggle ? "~" : "+") + new URL(options.path, c.runtime.getURL("")).href);
    });
  }
  var openEngine = c.sidePanel && c.sidePanel.open && c.sidePanel.open.bind(c.sidePanel);
  replace(c.sidePanel, "open", function (info) {
    var clicked = Date.now() - used < 1000;
    // The engine knows whether somebody asked, but a click on our button it doesn't see.
    return openEngine(info).catch(function (error) {
      if (/user gesture/i.test(error.message) && !clicked) throw error;
    }).then(function () { return openSide(info); });
  });

  replace(c.tabs, "query", function (info) {
    var asks = Object.assign({}, info);
    // For the engine every page is in a window of the type "popup".
    if (asks.windowType === "normal") delete asks.windowType;
    var current = asks.currentWindow || asks.lastFocusedWindow || asks.windowId === c.windows.WINDOW_ID_CURRENT;
    if (!windows || !current) return query(asks);
    return Promise.all([windows, c.windows.getLastFocused()]).then(function (found) {
      if (panel || found[1].id === found[0].own) {
        var front = found[0].front;
        if (!front || front.id === NEW_TAB.id) return front && !asks.url && asks.active !== false ? [front] : [];
        delete asks.currentWindow;
        delete asks.lastFocusedWindow;
        asks.windowId = front.windowId;
      }
      return query(asks);
    });
  });

  function full(url) { return new URL(url || "about:blank", c.runtime.getURL("")).href; }

  // The engine makes the page and says nothing about it.
  function opened(what) {
    return new Promise(function (resolve) {
      var limit = setTimeout(end, 5000);
      function end(tab) {
        clearTimeout(limit);
        c.tabs.onCreated.removeListener(end);
        resolve(tab);
      }
      c.tabs.onCreated.addListener(end);
      send(what);
    });
  }
  function open(url, active) { return opened((active === false ? "-" : "+") + full(url)); }
  replace(c.tabs, "create", function (info) { return open(info && info.url, info && info.active); });
  replace(c.windows, "create", function (info) {
    var urls = [].concat((info && info.url) || []);
    // A small window with a page of its own, such as the one where Bitwarden asks for a passkey.
    if (info && (info.type === "popup" || info.type === "panel") && urls.length === 1 && ownPage({ url: full(urls[0]) })) {
      return opened("=" + JSON.stringify({ u: full(urls[0]), w: info.width, h: info.height })).then(function (tab) {
        return { id: tab && tab.windowId, tabs: [tab], focused: true, type: "popup" };
      });
    }
    return Promise.all(urls.map(function (url) { return open(url); })).then(function (tabs) {
      return { id: tabs[0] && tabs[0].windowId, tabs: tabs, focused: true, type: "normal" };
    });
  });
  // Each page is a window for the engine, and closing that one would end the window of the browser around
  // it, with all its tabs.
  var removeWindow = c.windows.remove && c.windows.remove.bind(c.windows);
  replace(c.windows, "remove", function (id) {
    return query({ windowId: id }).then(function (tabs) {
      // None: the engine says what is wrong with this number.
      return tabs.length ? c.tabs.remove(tabs.map(function (tab) { return tab.id; })) : removeWindow(id);
    });
  });
  // The engine moves the page inside of our window, by the place of that window on the screen too: nothing of
  // it was left to see (Bitwarden sets its width at the start). Large, small and back work as they should.
  var update = c.windows.update && c.windows.update.bind(c.windows);
  replace(c.windows, "update", function (id, info) {
    var rest = Object.assign({}, info);
    ["left", "top", "width", "height"].forEach(function (name) { delete rest[name]; });
    if (rest.state === "fullscreen") delete rest.state;
    return update(id, rest);
  });
  replace(c.runtime, "openOptionsPage", function () {
    var manifest = c.runtime.getManifest();
    return open((manifest.options_ui && manifest.options_ui.page) || manifest.options_page).then(function () {});
  });
})();
