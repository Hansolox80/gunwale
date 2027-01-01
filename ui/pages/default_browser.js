// Whether links of other programs open here, and the button beside it: the same in Settings and in the
// setup. The system is asked when the row appears, when the person comes back to the window, and after
// the button, and only its answer is written. Until the first one the place of the text stays empty.
(function () {
  "use strict";

  var MB = window.MB;
  var OS = MB.meta.platform;
  var BUTTONS = { settings: "openSystemSettings", asks: "makeDefault", sets: "makeDefault", repairs: "repairDefault" };
  var NOTES = {
    settings: "defaultInSettings",
    asks: "defaultAsks",
    sets: "defaultHint",
    repairs: "defaultMoved",
    installed: OS === "macos" ? "defaultMoveFirst" : "notListed",
  };

  function t(key) { return MB.t("settings.startup." + key); }

  // `place`: the text, `button`: what can be done. Returns what to do with the answer, and with a new language.
  MB.defaultBrowser = function (place, button) {
    var standing = null;
    var unchanged = false; // the system kept the other browser
    var asked = false; // a second click would only ask again

    function render() {
      if (!standing) return;
      var isOurs = standing.links === true;
      var filesElsewhere = isOurs && standing.files === false;
      var parts = [t(isOurs ? "isDefault" : standing.links === false ? "isNotDefault" : "defaultUnknown")];
      if (filesElsewhere) parts.push(t("defaultFilesElsewhere"));
      else if (!isOurs) parts.push(t(unchanged ? "defaultUnchanged" : NOTES[standing.way]));
      var text = parts.join(" ");
      if (place.textContent !== text) place.textContent = text;
      place.classList.toggle("ok", isOurs && !filesElsewhere);
      var label = BUTTONS[standing.way];
      button.hidden = !label || (isOurs && !filesElsewhere);
      if (label) button.textContent = t(label);
    }

    function ask() {
      asked = false;
      MB.send({ cmd: "getDefaultBrowser" });
    }

    button.addEventListener("click", function () {
      if (asked) return;
      asked = true;
      MB.send({ cmd: "makeDefaultBrowser" });
    });
    window.addEventListener("focus", ask);
    ask();

    return {
      render: render,
      receive: function (msg) {
        standing = msg.standing;
        unchanged = msg.unchanged;
        asked = false;
        render();
      },
    };
  };
})();
