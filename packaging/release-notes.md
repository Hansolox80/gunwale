# Gunwale 1.0-b9 — Keel (Open Sea)

**Gunwale 1.0-b9** brings extensions on Windows, a main menu, Turkish and Hindi, and dark colors for websites. It is also in the Microsoft Store, where Microsoft signs it.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.9`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

---

## Highlights

### Extensions on Windows
- **Extensions of Chrome and Edge:** from both stores, a file or a folder. You read what each one may do before it is added.
- **What they can have:** a button on the toolbar with its number, their keyboard shortcuts, a New Tab page and a side panel. The last two stay off until you turn them on. An open side panel costs about 20 MB of RAM, plus what its own page needs.
- **More access is asked for:** a newer version or an extension that wants more waits for your answer.
- **What doesn't work:** scripts that you add to an extension never run, so Tampermonkey installs and opens but runs nothing; the browser says so before you add it. Extensions don't run in private windows, and the first one needs a restart. A side panel shows the same page on every tab. Picking a screen to record, signing in through the browser's identity window and accepting a download marked as dangerous aren't available to extensions, nor is a request made from a frame inside their own pages.

### Time Machine
- **Off until you turn it on:** also if you used it before. Going back to 1.0-b8 makes it save again.
- **What you saved stays:** you can read and delete it while saving is off.

### Main menu and looks
- **A main menu:** the button with three lines opens tabs, windows, bookmarks, history, downloads, zoom, print and settings.
- **Dark colors on websites:** off until you turn it on, with exceptions by site and an optional toolbar button. Photos and videos keep their colors.
- **Twenty icon styles** for the browser, all with the ship of the logo.
- **The address bar is in the middle** of the window; buttons without room go into a menu.
- **Larger text in Windows** no longer makes the page cover the toolbar or cuts the panels.

### Languages
- **Turkish and Hindi:** the browser now speaks six languages.

### Microsoft Store
- **Signed by Microsoft:** Gunwale is in the [Microsoft Store](https://apps.microsoft.com/detail/9ncj4p9cd14q). That copy is updated by the Store; the installer here stays for who prefers it.

### Tabs, windows and profiles
- **A tab leaves its window:** drag it out or into another window without loading it again. `Ctrl+N` opens a window on Windows.
- **Profiles:** keep work and home apart, each with its own sign-ins, history, passwords and extensions.
- **Bring your open tabs:** the import saves the tabs of your other browser as a workspace, and finds Helium, Arc on macOS and the new folder of Zen.
- **Default browser:** Settings shows what the system says, and Windows lets you choose it again after a refusal.

### Files and downloads
- **Files open by what they are:** a PDF, picture, text, sound or video with the wrong label opens in a tab, and a file the browser can't show is no longer copied without a word.
- **Downloads no longer stand at 1 %** when a server falls silent: the browser asks once more or says why it ended.

### Privacy and control
- **Automatic updates off means off:** a download under way stops and nothing waits to be installed. *Check now* still works.
- **One switch for the ad blocker** on every site, in the shield.
- **Questions of sites** come in one panel of the browser, and Settings lists your answers so you can take them back.
- **Memory in the statistics** now counts every process of the browser and says how.

### Fixes
- **Windows:** *View page source* shows the source; the middle button closes tabs in a long list; films, calls and playlists go on in a tab behind; sign-in windows without a size get their answer; the right password of an HTTP sign-in opens the page; a second start on another virtual desktop opens a window there; no grey flash before a site.
- **Linux:** no blank pages with WebKitGTK 2.54; sound and video open on Arch and CachyOS; no empty window with older NVIDIA drivers; no dark holes on X11; films in full screen have a picture without a graphics card; pictures can be pasted; a site asks before it reads the clipboard; pages nobody sees give memory back; links open here on XFCE.
- **macOS:** windows to sign in talk to the page that opened them; the tabs of a private window are one session; the window follows the mouse when dragged by the row of tabs; `http://` opens for names of a local network; sites are told that passkeys don't work here, and ask another way.
- **Bookmarks:** every bookmark can be reached and moved, a new folder can be made from the bar, and clicks in a row remove one bookmark each.
- **Ads in YouTube videos** that came another way are taken out too.

---

## Going back to 1.0-b8

**Time Machine saves pages again in 1.0-b8.** In 1.0-b9 it is off until you turn it on, also if you used it before. 1.0-b8 has no such switch, so after going back it saves pages as before, in the way you had chosen (by itself, unless you changed that). The copies you already have stay. 1.0-b8 forgets the switch, so it is off again when you return to 1.0-b9.

## Memory on Linux, next to WebKit's MiniBrowser

Gunwale takes a little more than the engine's own test browser with little open, and less with many sites or after closing tabs. Memory is PSS in MB of the browser and every engine process (video memory not counted): median of three rounds, lowest to highest in brackets.

| Case | Gunwale | MiniBrowser |
| --- | --- | --- |
| New Tab page | 216 (215–220) | 203 (203–204) |
| Two Wikipedia pages | 479 (473–483) | 469 (463–473) |
| Ten real sites | 1,889 (1,812–1,915) | 2,527 (2,294–2,568) |
| Two minutes after closing the ten sites | 289 (287–289) | 1,407 (1,344–1,409) |
| Thirty local pages | 1,795 (1,793–1,800) | 1,917 (1,906–1,924) |
| Two minutes after closing the thirty | 259 (258–262) | 285 (285–286) |

**How it was measured**

- One computer: Dell Alienware 14, Intel i5-4200M held at 798 MHz, 16 GB, pages drawn by Intel HD 4600, X11, WebKitGTK 2.50.3 (Ubuntu 24.04 packages), window of 1100 × 760.
- Gunwale: a release build of commit `4f85713` with a profile of its own and its ad blocker on, as it comes. This was before 1.0-b9 was finished: Time Machine was still on by default. For Gunwale the first three rows have four rounds.
- MiniBrowser: from the same system package, private window, no ad blocker. Both ran with `WEBKIT_DMABUF_RENDERER_FORCE_SHM=1`, which Gunwale sets by itself on this computer.
- Read from `/proc/PID/smaps_rollup`, 25 seconds on the New Tab page and 30 seconds after the last site or tab.
- Sites: wikipedia.org, Wikipedia's article "Web browser", GitHub, BBC News, YouTube, Stack Overflow, Reddit, The Guardian, Hacker News and MDN. They change from day to day.
- After its tabs are closed MiniBrowser keeps 12 engine processes, which is where its 1.4 GB come from.
- The difference with ten sites has not been traced to the ad blocker: with it off Gunwale took 1,894 MB (1,694 to 2,183).

---

## New contributors and thanks

To [@ItzKubass](https://github.com/ItzKubass) for the pull requests [#55](https://github.com/Hansolox80/gunwale/pull/55) (View page source on Windows), [#63](https://github.com/Hansolox80/gunwale/pull/63) (the empty row in private New Tab pages) and [#66](https://github.com/Hansolox80/gunwale/pull/66) (playlists in background tabs). 1.0-b9 corrects the three with code of its own.

To [@emreucar0402](https://github.com/emreucar0402) for the Turkish translation ([#67](https://github.com/Hansolox80/gunwale/pull/67)), reviewed and completed for 1.0-b9, and for first versions of extensions ([#34](https://github.com/Hansolox80/gunwale/pull/34)) and of tabs that move between windows ([#48](https://github.com/Hansolox80/gunwale/pull/48)).

To [@abhirukprashan](https://github.com/abhirukprashan) for virtual desktops ([#21](https://github.com/Hansolox80/gunwale/pull/21)) and bookmark folders ([#39](https://github.com/Hansolox80/gunwale/pull/39)), to [@Sqv1nx](https://github.com/Sqv1nx) for pasted pictures ([#41](https://github.com/Hansolox80/gunwale/pull/41)), and to [@Priinc3](https://github.com/Priinc3), who found the macOS defects that nobody here could see and proposed fixes ([#70](https://github.com/Hansolox80/gunwale/pull/70), [#71](https://github.com/Hansolox80/gunwale/pull/71), [#72](https://github.com/Hansolox80/gunwale/pull/72)).

And to those who reported what this version corrects or asked for what it adds: @1stBM, @Sayyedhash888, @kikomoth, @DeadLyBro, @itzLachko, @FireDev0, @kdkk123456, @meyt, @suhailmohad42-star, @patrickfiolet, @shemesz, @paulgegenyi, @rodrigotrevelin, @ameeroz1995, @unOmni, @vmhomelab and @dexyytm.

---

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.9-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.9-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.9-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 and OpenSSL 3. The `.deb` installs them; for the other files, [one command for your system](https://github.com/Hansolox80/gunwale#what-linux-needs) does.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.9_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.9_amd64.deb`). |
| `Gunwale-v1.0.0-beta.9-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.9-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.9-linux-x86_64` | Standalone release binary. |

### Linux (ARM64)
> **Requirement:** the same as above, on Ubuntu 24.04, Debian 13 or a system as new as those.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.9_arm64.deb` | Debian / Ubuntu package. |
| `Gunwale-v1.0.0-beta.9-linux-aarch64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.9-linux-aarch64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.9-linux-aarch64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.9-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.9-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.9-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.9-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

The files of this release have **no commercial signature**. The copy in the [Microsoft Store](https://apps.microsoft.com/detail/9ncj4p9cd14q) is signed by Microsoft. For the files here, two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.9-windows-x64-setup.exe --repo Hansolox80/gunwale
```

**That it arrived whole**, with `SHA256SUMS.txt` in the same folder:

```sh
# Linux
sha256sum -c SHA256SUMS.txt --ignore-missing
# macOS
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

```powershell
# Windows (PowerShell): compare with the line of the file in SHA256SUMS.txt
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.9-windows-x64-setup.exe
```

### Install Warnings on First Run
- **Windows SmartScreen:** *Windows protected your PC* → **More info → Run anyway** (*Mais informações → Executar assim mesmo*).
- **macOS Gatekeeper:** move the app to Applications and run `xattr -cr /Applications/Gunwale.app` once.

---

## Known Beta Limitations
- Installers and binaries have no commercial signature, so Windows SmartScreen, macOS Gatekeeper or an antivirus may show a warning.
- macOS builds pass compilation, lint and automated tests, but have not yet been tested by hand on physical macOS hardware. That includes updates there.
- On macOS, WebKit has no way to send the Global Privacy Control and Do Not Track headers, and the vault key is kept in a protected file.
- On Linux computers with ARM64, *Update and restart* isn't there yet: download the new version from the release page.
- On Linux, films with copy protection (Netflix, Disney+, Prime Video) don't play: the web engine of the distributions has no Widevine.
- Google can refuse the sign-in of an account in browsers built on WebView2, whatever they do: see [Common questions](https://github.com/Hansolox80/gunwale#common-questions).
- On Linux, downloads use one connection and cannot be paused unless you retry them or use *Ask where to save*.
- Pasting a long text copied from a web page can take a few seconds in rich editors such as Gemini, and a whole article can hold the tab for much longer: the editor works through the formatting that comes with the text. On Windows it took no longer than in Microsoft Edge in our tests; on Linux it takes longer than on Windows. Plain text is much faster, for example after passing it through Notepad.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; popups with a size and sign-in windows keep it.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b9** traz extensões no Windows, um menu principal, turco e hindi e cores escuras para os sites. Também está na Microsoft Store, onde a Microsoft o assina.

- **Extensões do Chrome e do Edge no Windows:** das duas lojas, de um arquivo ou de uma pasta. Você lê o que cada uma pode fazer antes de adicionar.
- **Máquina do Tempo desligada:** até você ligar, mesmo se já usava. Voltar para a 1.0-b8 faz ela salvar de novo.
- **Menu principal:** o botão de três linhas abre abas, janelas, favoritos, histórico, downloads, zoom, impressão e configurações.
- **Turco e hindi:** o navegador agora fala seis idiomas.
- **Assinado pela Microsoft:** a versão da Microsoft Store é atualizada pela Store. O instalador do GitHub continua existindo.
-->

<!-- fr
**Gunwale 1.0-b9** apporte les extensions sous Windows, un menu principal, le turc et l’hindi, et des couleurs sombres pour les sites. Il est aussi dans le Microsoft Store, où Microsoft le signe.

- **Extensions de Chrome et d’Edge sous Windows :** depuis les deux boutiques, un fichier ou un dossier. Vous lisez ce que chacune peut faire avant de l’ajouter.
- **Machine à remonter le temps désactivée :** jusqu’à ce que vous l’activiez, même si vous l’utilisiez. Revenir à la 1.0-b8 la fait enregistrer à nouveau.
- **Menu principal :** le bouton à trois traits ouvre onglets, fenêtres, favoris, historique, téléchargements, zoom, impression et paramètres.
- **Turc et hindi :** le navigateur parle maintenant six langues.
- **Signé par Microsoft :** la version du Microsoft Store est mise à jour par le Store. L’installateur de GitHub reste disponible.
-->

<!-- ru
**Gunwale 1.0-b9** приносит расширения в Windows, главное меню, турецкий и хинди и тёмные цвета для сайтов. Он также есть в Microsoft Store, где его подписывает Microsoft.

- **Расширения Chrome и Edge в Windows:** из обоих магазинов, из файла или папки. Перед добавлением вы видите, что каждое из них сможет делать.
- **Машина времени выключена:** пока вы её не включите, даже если пользовались ею. После возврата к 1.0-b8 она снова сохраняет страницы.
- **Главное меню:** кнопка с тремя полосками открывает вкладки, окна, закладки, историю, загрузки, масштаб, печать и настройки.
- **Турецкий и хинди:** теперь в браузере шесть языков.
- **Подпись Microsoft:** версию из Microsoft Store обновляет сам Store. Установщик на GitHub остаётся.
-->

<!-- tr
**Gunwale 1.0-b9** Windows’a uzantıları, bir ana menüyü, Türkçe ve Hintçeyi ve web siteleri için koyu renkleri getiriyor. Ayrıca Microsoft Store’da; orada Microsoft imzalıyor.

- **Windows’ta Chrome ve Edge uzantıları:** iki mağazadan, bir dosyadan veya klasörden. Eklemeden önce her birinin neler yapabileceğini okursunuz.
- **Zaman Makinesi kapalı:** daha önce kullansanız bile siz açana kadar kapalıdır. 1.0-b8’e dönmek yeniden kaydetmesine yol açar.
- **Ana menü:** üç çizgili düğme sekmeleri, pencereleri, yer imlerini, geçmişi, indirmeleri, yakınlaştırmayı, yazdırmayı ve ayarları açar.
- **Türkçe ve Hintçe:** tarayıcı artık altı dil konuşuyor.
- **Microsoft imzalı:** Microsoft Store sürümünü Store günceller. GitHub’daki yükleyici duruyor.
-->

<!-- hi
**Gunwale 1.0-b9** Windows पर एक्सटेंशन, एक मेन मेन्यू, तुर्की और हिन्दी, और वेबसाइटों के लिए गहरे रंग लाता है। यह Microsoft Store पर भी है, जहाँ Microsoft इस पर हस्ताक्षर करता है।

- **Windows पर Chrome और Edge के एक्सटेंशन:** दोनों स्टोर से, किसी फ़ाइल या फ़ोल्डर से। जोड़ने से पहले आप पढ़ते हैं कि हर एक्सटेंशन क्या कर सकता है।
- **टाइम मशीन बंद है:** जब तक आप उसे चालू न करें, चाहे आप पहले उसे इस्तेमाल करते रहे हों। 1.0-b8 पर लौटने से वह फिर से सेव करने लगती है।
- **मेन मेन्यू:** तीन रेखाओं वाला बटन टैब, विंडो, बुकमार्क, इतिहास, डाउनलोड, ज़ूम, प्रिंट और सेटिंग खोलता है।
- **तुर्की और हिन्दी:** ब्राउज़र अब छह भाषाएँ बोलता है।
- **Microsoft के हस्ताक्षर:** Microsoft Store वाले संस्करण को Store अपडेट करता है। GitHub वाला इंस्टॉलर बना रहता है।
-->
