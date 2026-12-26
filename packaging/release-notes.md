# Gunwale 1.0-b7.1 — Keel (Open Sea)

**Gunwale 1.0-b7.1** fixes websites whose address starts with “gunwale”, such as `gunwale.netlify.app`, which showed “Page not found” instead of the site. It also has everything new in 1.0-b7: French and Russian, search in Settings, and safer downloads on Windows.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.7.1`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

---

## Highlights

### Fixed in 1.0-b7.1
- **Websites that start with “gunwale”:** addresses such as `gunwale.netlify.app` open as any other site. The browser took them for its own pages.

### Languages
- **French and Russian:** the whole browser, from the first screen to error messages, updates and `--help`. Change it in `Settings → Appearance` or on the welcome screen; nothing restarts. Only the language in use stays in memory.

### Settings
- **Search:** type in the field at the top of Settings, or press `Ctrl+F` or `/` there. It looks at names, descriptions, choices and sections, and accents, capitals and `ё`/`е` make no difference. `Enter` goes to the first result and marks it for a moment; `Esc` clears.

### Windows
- **Videos in recordings and shared screens:** on some computers, Discord, OBS and other programs saw a black box where a page plays a video. Videos are now drawn with the page, so that they can be recorded. The graphics card still decodes them, and protected films stay black. Turn it off in `Settings → Performance & memory`.
- **Black window after restoring:** a maximized window that came back from the taskbar could stay black with a second monitor to the left. It now takes the size of the right monitor, and its pages are there from the first moment. A minimized window also stops drawing.

### Fixes
- **Long file names with accents:** a download keeps its letters and its ending when the name is too long for the disk, also when the server sends it in an older way.
- **Maximized after an update:** the window comes back maximized when the browser restarts to update.
- **Private window that froze on Windows:** when an accessibility tool pressed the `New private window` button, that window could stay black and the whole browser stopped answering.
- **Ad blocker with the Full lists:** one filter that the web engine can't read no longer turns off every other hiding filter of a site. Ads and banners that stayed on sites such as YouTube are now hidden.

### Safety on Windows
- **Downloads carry the mark of the Internet:** Windows and Office can warn before they open a file, as with other browsers. The mark never says which site the file came from.
- **Microsoft SmartScreen, if you want it:** off by default, because it sends Microsoft the addresses that you open. Turn it on in `Settings → Search & privacy` to have known dangerous sites blocked. Private windows never use it.

---

## New contributors

Thank you to [@itsvoltre](https://github.com/itsvoltre), who proposed and first wrote several of the changes of 1.0-b7 in [#5](https://github.com/Hansolox80/gunwale/pull/5) and [#6](https://github.com/Hansolox80/gunwale/pull/6): SmartScreen and the mark of the Internet on downloads, videos in screen recordings, search in Settings, French, and the fix for the black maximized window.

---

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.7.1-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.7.1-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.7.1-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libsoup-3.0-0`). For MP4 video, also install `gstreamer1.0-libav`.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.7.1_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.7.1_amd64.deb`). |
| `Gunwale-v1.0.0-beta.7.1-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.7.1-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.7.1-linux-x86_64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.7.1-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.7.1-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.7.1-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.7.1-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

Gunwale has **no commercial signature yet** (a Microsoft Store release is planned). Two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.7.1-windows-x64-setup.exe --repo Hansolox80/gunwale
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
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.7.1-windows-x64-setup.exe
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
**Gunwale 1.0-b7.1** corrige sites cujo endereço começa com “gunwale”, como `gunwale.netlify.app`, que mostravam “Página não encontrada” em vez do site. Também traz as novidades da 1.0-b7: francês e russo, busca nas Configurações e downloads mais seguros no Windows.

- **Sites que começam com “gunwale”:** endereços como `gunwale.netlify.app` abrem como qualquer outro site. O navegador os confundia com as próprias páginas.
- **Francês e russo:** o navegador inteiro, da primeira tela às mensagens de erro. Muda na hora, sem reiniciar.
- **Busca nas Configurações:** digite no campo do topo, ou use `Ctrl+F` ou `/`. Acentos e maiúsculas não fazem diferença.
- **Vídeos em gravações de tela:** em alguns computadores, Discord e OBS mostravam um quadro preto no lugar do vídeo. Agora ele é desenhado junto com a página. Filmes protegidos continuam pretos.
- **Janela preta ao restaurar:** com um segundo monitor à esquerda, a janela maximizada podia voltar preta da barra de tarefas. Agora ela usa o tamanho do monitor certo.
- **Mais segurança no Windows:** os downloads levam a marca da internet, sem dizer de qual site vieram. O SmartScreen é opcional e vem desligado.
-->

<!-- fr
**Gunwale 1.0-b7.1** corrige les sites dont l’adresse commence par « gunwale », comme `gunwale.netlify.app`, qui affichaient « Page introuvable » à la place du site. Elle apporte aussi les nouveautés de la 1.0-b7 : le français et le russe, la recherche dans les paramètres et des téléchargements plus sûrs sous Windows.

- **Sites qui commencent par « gunwale » :** les adresses comme `gunwale.netlify.app` s’ouvrent comme tout autre site. Le navigateur les prenait pour ses propres pages.
- **Français et russe :** tout le navigateur, du premier écran aux messages d’erreur. Le changement est immédiat, sans redémarrage.
- **Recherche dans les paramètres :** tapez dans le champ en haut, ou utilisez `Ctrl+F` ou `/`. Les accents et les majuscules ne comptent pas.
- **Vidéos dans les enregistrements d’écran :** sur certains ordinateurs, Discord et OBS montraient un cadre noir à la place de la vidéo. Elle est maintenant dessinée avec la page. Les films protégés restent noirs.
- **Fenêtre noire à la restauration :** avec un second écran à gauche, la fenêtre agrandie pouvait revenir noire de la barre des tâches. Elle prend maintenant la taille du bon écran.
- **Plus de sécurité sous Windows :** les téléchargements portent la marque d’Internet, sans dire de quel site ils viennent. SmartScreen est facultatif et désactivé au départ.
-->

<!-- ru
**Gunwale 1.0-b7.1** исправляет сайты, адрес которых начинается с «gunwale», например `gunwale.netlify.app`: вместо сайта появлялось «Страница не найдена». В ней есть и всё новое из 1.0-b7: французский и русский языки, поиск в настройках и более безопасные загрузки в Windows.

- **Сайты, которые начинаются с «gunwale»:** адреса вроде `gunwale.netlify.app` открываются как любой другой сайт. Браузер принимал их за собственные страницы.
- **Французский и русский:** весь браузер, от первого экрана до сообщений об ошибках. Язык меняется сразу, без перезапуска.
- **Поиск в настройках:** введите слово в поле вверху или нажмите `Ctrl+F` или `/`. Регистр и буквы `ё`/`е` не важны.
- **Видео в записи экрана:** на некоторых компьютерах Discord и OBS показывали вместо видео чёрный прямоугольник. Теперь видео рисуется вместе со страницей. Защищённые фильмы остаются чёрными.
- **Чёрное окно после восстановления:** если второй монитор стоит слева, развёрнутое окно могло вернуться с панели задач чёрным. Теперь оно берёт размер нужного монитора.
- **Больше безопасности в Windows:** загрузки получают метку интернета, но без указания сайта. SmartScreen необязателен и изначально выключен.
-->
