"""The names of the interface fonts in Settings while the language changes, in the real program on Windows.

    python benchmarks/settings_language.py target/debug/gunwale.exe

A clean profile. With each font selected, every language of the browser is picked in the list of Settings.
Each time the closed field has to show the name of that font in that language (what the engine says it
shows, not only what the page asked for), the list has to have the names of that language, the choice has
to be the same and the font of the page too. A picture of the last state of each language is printed.
The page is driven through the debugging port of WebView2; other systems have none.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import devtools
import leftovers
from leftovers import WINDOWS, windows
from time_machine import press_ctrl, write

PORT = 9333
ROOT = Path(__file__).resolve().parent.parent
FONTS = {"system": "fontSystem", "sans": "fontSans", "geometric": "fontGeometric", "mono": "fontMono"}

failures = []


def check(what, right, found=""):
    print(f"settings language: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({found})'}")
    if not right:
        failures.append(what)


def until(right, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        found = right()
        if found:
            return found
        time.sleep(0.3)
    return None


def settings_target():
    found = devtools.target(PORT, lambda p: "settings" in p.get("url", ""))
    return found and found["webSocketDebuggerUrl"]


def main():
    if not WINDOWS:
        print("settings language: only the engine of Windows has a debugging port")
        return
    locales = {path.stem: json.loads(path.read_text(encoding="utf-8")) for path in (ROOT / "ui" / "locales").glob("*.json")}
    folder = Path(tempfile.mkdtemp(prefix="gunwale-language-"))
    (folder / "config").mkdir()
    settings = {"version": 2, "onboardingCompleted": True, "language": "pt-BR", "updates": {"autoCheck": False}}
    (folder / "config" / "config.json").write_text(json.dumps(settings))
    # A debug build reads this one. The variable of WebView2 is ignored where the program runs as administrator.
    env = os.environ | {"MB_PROFILE_DIR": str(folder), "MB_DEBUG_PORT": str(PORT)}
    browser = subprocess.Popen([str(Path(sys.argv[1]).resolve())], env=env,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        check("the window opens", until(lambda: windows(browser.pid), 60))
        time.sleep(3)
        press_ctrl("l")
        write("gunwale://settings/#appearance")
        address = until(settings_target, 60)
        found = devtools.open_pages(PORT)
        check("Settings answers on the debugging port", address,
              found if isinstance(found, str) else [p.get("url") for p in found])
        if not address:
            return
        page = devtools.Page(address)
        font_field = 'select[data-bind="appearance.uiFont"]'
        check("the section is there", until(lambda: page.run(f"!!document.querySelector('{font_field}')"), 60))

        def choose(selector, value):
            page.run(f"(function(s){{s.value={json.dumps(value)};s.dispatchEvent(new Event('change',{{bubbles:true}}));}})"
                     f"(document.querySelector({json.dumps(selector)}))")

        state = (f"(function(s){{return {{value:s.value,names:[].map.call(s.options,function(o){{return o.textContent}}),"
                 f"font:document.documentElement.dataset.font,lang:document.documentElement.lang}}}})"
                 f"(document.querySelector('{font_field}'))")
        order = ["pt-BR"] + sorted(code for code in locales if code != "pt-BR") + ["pt-BR"]
        for font in FONTS:
            choose(font_field, font)
            check(f"{font} is applied", until(lambda: page.run(state)["font"] == font, 15), page.run(state))
            for language in order:
                choose("#language-select", language)
                texts = locales[language]["settings"]["appearance"]
                names = [texts[key] for key in FONTS.values()]
                until(lambda: page.run(state)["names"] == names, 15)
                time.sleep(0.5)
                seen, shown = page.run(state), page.shown(font_field)
                check(f"{font} in {language}: the field shows \"{texts[FONTS[font]]}\"", shown == texts[FONTS[font]], shown)
                check(f"{font} in {language}: the list, the choice and the font of the page",
                      (seen["names"], seen["value"], seen["font"]) == (names, font, font), seen)
                if font == "mono":
                    # The language and the font, side by side with their names, for a person to look at.
                    box = page.run("(function(){var s=document.querySelector('#language-select');s.scrollIntoView();"
                                   "var r=s.closest('.card').getBoundingClientRect();"
                                   "return {x:r.x+scrollX,y:r.y+scrollY,width:r.width,height:r.height}})()")
                    time.sleep(0.5)
                    picture = page.ask("Page.captureScreenshot", clip=box | {"scale": 0.5})["data"]
                    print(f"settings language picture {language}: {picture}")
    finally:
        for window in windows(browser.pid):
            leftovers.close(window)
        try:
            browser.wait(30)
        except subprocess.TimeoutExpired:
            browser.kill()


main()
sys.exit(1 if failures else 0)
