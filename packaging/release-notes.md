# Gunwale 1.0-b8 — Keel (Open Sea)

**Gunwale 1.0-b8** can be shaped to your taste, from the keyboard shortcuts to the New Tab page. On Windows it installs and uninstalls without asking for administrator rights. It also corrects more than a hundred defects, some of them important: read *Fixes* below.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.8`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

---

## Highlights

### Make it yours
- **Themes:** 18 instead of 10, with one for light and one for dark that follow the system while the browser is open. Pick an accent colour for any theme, or start from one and save up to 30 of your own.
- **Keyboard shortcuts you can change:** 44 commands in `Settings → Search & shortcuts`, with a warning when two would use the same keys.
- **Search engines with a keyword:** type `yt rust` in the address bar to search YouTube, or add engines of your own.
- **New Tab page:** patterns, gradients or a photo with blur and dimming; clock, greeting, notes and a summary; four ready layouts; or a blank page or any address instead.
- **Layout:** three densities, a narrow sidebar that opens under the pointer, more toolbar buttons, corners, interface size and animations.
- **Tabs:** choose what a double click or the wheel does, and whether the browser asks before it closes a window with several tabs.
- **One file for all of it:** export and import your customization. Passwords, cookies, history and privacy choices are never in it.

### Links
- **Links open behind the page you are reading:** middle click, `Ctrl`+click and *Open link in new tab* work the same on Windows, Linux and macOS. Add `Shift` to go to the new tab.
- **The address of a link** shows in a corner while the pointer is over it.

### Windows
- **No administrator rights:** a copy in your own folder installs, updates and uninstalls without a question from Windows. Only an installation for everyone still asks.
- **Less memory while minimized**, and more ways to keep fewer tabs awake in `Settings → Performance & memory`.

### Fixes
- **Text you typed stays:** a tab that went to sleep by itself could lose what was written in its fields.
- **Calls work with the default settings:** on Windows, voice and video calls could not connect on services without a relay of their own.
- **Private windows:** resetting settings or clearing data there no longer touches, or pretends to touch, what belongs to the normal profile.
- **Clear browsing data clears all of it:** also the engine's own history, the visited sites of the statistics and, on Windows, text typed in forms.
- **Text typed in the browser's own pages:** on Windows, the engine kept searches and some vault fields (never passwords or card numbers) in a file of the profile. The first start of this version removes them.
- **Settings and tabs survive a damaged file:** one value that can't be read no longer costs all the others.
- **No empty window** when a tab goes from a page of the browser to a website.
- **Downloads:** cancelling always works, another file with the same name is never replaced, and a pause no longer makes the download fail.
- **Linux and macOS:** shortcuts work while a frame of the page has the keyboard, and with Russian or Greek layouts. On macOS, `⌘C`, `⌘V` and the other usual keys have the menu that they need.

---

## New contributors

Thank you to [@itsvoltre](https://github.com/itsvoltre), who proposed and first wrote the links that open in the background and the address in the corner, in [#7](https://github.com/Hansolox80/gunwale/pull/7).

---

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.8-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.8-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.8-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libsoup-3.0-0`). For MP4 video, also install `gstreamer1.0-libav`.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.8_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.8_amd64.deb`). |
| `Gunwale-v1.0.0-beta.8-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.8-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.8-linux-x86_64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.8-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.8-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.8-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.8-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

Gunwale has **no commercial signature yet** (a Microsoft Store release is planned). Two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.8-windows-x64-setup.exe --repo Hansolox80/gunwale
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
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.8-windows-x64-setup.exe
```

### Install Warnings on First Run
- **Windows SmartScreen:** *Windows protected your PC* → **More info → Run anyway** (*Mais informações → Executar assim mesmo*).
- **macOS Gatekeeper:** move the app to Applications and run `xattr -cr /Applications/Gunwale.app` once.

---

## Known Beta Limitations
- Installers and binaries have no commercial signature, so Windows SmartScreen, macOS Gatekeeper or an antivirus may show a warning.
- macOS builds pass compilation, lint and automated tests, but have not yet been tested by hand on physical macOS hardware. That includes updates there.
- On macOS, WebKit has no way to send the Global Privacy Control and Do Not Track headers, and the vault key is kept in a protected file.
- On Linux, downloads use one connection and cannot be paused unless you retry them or use *Ask where to save*.
- Pasting a long text copied from a web page can take a few seconds in rich editors such as Gemini, and a whole article can hold the tab for much longer: the editor works through the formatting that comes with the text. On Windows it took no longer than in Microsoft Edge in our tests; on Linux it takes longer than on Windows. Plain text is much faster, for example after passing it through Notepad.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; sized sign-in popups keep it.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b8** fica do seu jeito, dos atalhos de teclado à Nova Aba. No Windows, instala e desinstala sem pedir permissão de administrador. Também corrige mais de cem defeitos.

- **Personalização:** 18 temas, cor de destaque, densidade, barra lateral que abre com o ponteiro, atalhos que você muda e tudo em um arquivo para levar.
- **Links em segundo plano:** o botão do meio e `Ctrl`+clique abrem a aba atrás da página, e o endereço do link aparece no canto.
- **Buscadores com palavra-chave:** digite `yt rust` para buscar no YouTube, ou adicione os seus.
- **O que você digitou fica:** uma aba que dormia sozinha podia perder o texto escrito nos campos da página.
- **Chamadas de voz e vídeo no Windows:** agora conectam com as configurações de fábrica, também em serviços sem retransmissor próprio.
-->

<!-- fr
**Gunwale 1.0-b8** s’adapte à vos goûts, des raccourcis clavier à la page Nouvel onglet. Sous Windows, il s’installe et se désinstalle sans droits d’administrateur. Cette version corrige aussi plus de cent défauts.

- **Personnalisation :** 18 thèmes, couleur d’accent, densité, barre latérale qui s’ouvre sous le pointeur, raccourcis modifiables et un fichier pour tout emporter.
- **Liens en arrière-plan :** le bouton du milieu et `Ctrl`+clic ouvrent l’onglet derrière la page, et l’adresse du lien s’affiche dans un coin.
- **Moteurs de recherche avec mot-clé :** tapez `yt rust` pour chercher sur YouTube, ou ajoutez les vôtres.
- **Le texte saisi reste :** un onglet qui se mettait en veille tout seul pouvait perdre ce qui était écrit dans ses champs.
- **Appels vocaux et vidéo sous Windows :** ils aboutissent avec les réglages d’origine, même si le service n’a pas de relais.
-->

<!-- ru
**Gunwale 1.0-b8** настраивается на ваш вкус: от сочетаний клавиш до новой вкладки. В Windows он устанавливается и удаляется без прав администратора. Исправлено больше ста ошибок.

- **Настройка внешнего вида:** 18 тем, цвет акцента, плотность, боковая панель под указателем, свои сочетания клавиш и один файл со всеми настройками.
- **Ссылки в фоне:** средняя кнопка и `Ctrl`+щелчок открывают вкладку за страницей, а адрес ссылки виден в углу.
- **Поиск по ключевому слову:** введите `yt rust`, чтобы искать на YouTube, или добавьте свои системы.
- **Введённый текст остаётся:** вкладка, которая засыпала сама, могла потерять написанное в полях страницы.
- **Голосовые и видеозвонки в Windows:** теперь соединяются со стандартными настройками, даже если у сервиса нет ретранслятора.
-->
