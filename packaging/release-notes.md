# Gunwale 1.0-b8 — Keel (Open Sea)

**Gunwale 1.0-b8** can be shaped to your taste, from the keyboard shortcuts to the New Tab page. On Windows it installs and uninstalls without asking for administrator rights. It also corrects more than a hundred defects, some of them important: read *Fixes* below.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.8`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

---

## Highlights

### Time Machine
- **See what changed in a page:** Gunwale can keep copies of the pages you visit, only on your computer, and compare two of them: the text line by line, the appearance side by side, the links and the images.
- **Get back what is gone:** read a saved page offline, copy its text, save its images, or export it.
- **Bring back your tabs:** open the tabs of another day, or only some of them, in a new window.
- **You decide:** save pages by itself, only the sites you watch, or only when you ask, under a limit of disk space. What you type, sign-in and payment pages and private windows are never saved.

### Make it yours
- **Themes:** 18 instead of 10, with one for light and one for dark that follow the system while the browser is open. Pick an accent colour for any theme, or start from one and save up to 30 of your own.
- **Keyboard shortcuts you can change:** 47 commands in `Settings → Search & shortcuts`, with a warning when two would use the same keys.
- **Search engines with a keyword:** type `yt rust` in the address bar to search YouTube, or add engines of your own.
- **New Tab page:** patterns, gradients or a photo with blur and dimming; clock, greeting, notes and a summary; three complete pages to start from; or a blank page or any address instead.
- **Layout:** three densities, a narrow sidebar of icons that opens over the page under the pointer, more toolbar buttons, corners, interface size and animations.
- **Tabs:** choose what a double click or the wheel does, and whether the browser asks before it closes a window with several tabs.
- **One file for all of it:** export and import your customization. Passwords, cookies, history and privacy choices are never in it.

### Workspaces and sites as apps
- **Workspaces:** save the tabs and groups of a window under a name with *Workspaces…*, in the menu of a tab or of the New Tab page. They come back asleep and load when you click them.
- **Install a site as an app (first phase, Windows):** *Install site as app…* gives a site a window of its own, with shortcuts on the desktop and in the Start menu. Nothing runs while it is closed. Its own button in the taskbar isn't there yet.
- **Bookmarks:** a right click on the bookmarks bar opens a menu, and the address of a bookmark can be edited.
- **A click on the open tab** goes to the top of its page, and a third one goes back to where you were.

### Links
- **Links open behind the page you are reading:** middle click, `Ctrl`+click and *Open link in new tab* work the same on Windows, Linux and macOS. Add `Shift` to go to the new tab.
- **The address of a link** shows in a corner while the pointer is over it.

### Windows
- **No administrator rights:** a copy in your own folder installs, updates and uninstalls without a question from Windows. Only an installation for everyone still asks.
- **Less RAM at rest:** 20 s after the last use, the browser gives back to Windows what it doesn't need at that moment. A New Tab at rest holds 23 MB instead of 95, and four real websites 156 MB instead of 288. It takes more while you use it, and the memory that Windows reserves for it (private bytes) stays about the same: [how it was measured](https://github.com/Hansolox80/gunwale#benchmarks-windows).
- **More ways to keep fewer tabs awake** in `Settings → Performance & memory`.

### Linux
- **Files for ARM64 computers:** a `.deb`, an AppImage and a tarball. New versions are installed by hand there for now.
- **Sites that need a database work**, WhatsApp Web among them. A switch in Settings turns that off.
- **An animated change of page** no longer closes the browser on computers without a graphics card.

### Fixes
- **Full screen fills the whole screen** on Windows, for videos and with `F11`.
- **Netflix, YouTube and Google on Windows:** protected films play instead of stopping with `D7701-1003`, the ads in YouTube videos are blocked, and a protection of ours no longer makes Google refuse the sign-in in private windows or with *Strict* privacy.
- **A stronger ad blocker:** the uBlock list came only in part, and a list that failed was asked for again a week later without a word. Lists that are missing are named now, with the reason. On Windows, the ads in frames were never stopped.
- **Sites can't open tabs and windows by themselves** on Windows and macOS. On Windows the shield says when one tried, and can open it.
- **Downloads on Windows:** programs no longer stay at `0 B`, a lost connection is tried again, and a download that can't end says why. With the SmartScreen option on, a file that Microsoft doesn't know asks *Keep* or *Discard*.
- **The AppImage says what is missing** on Arch, CachyOS, Fedora and other systems, with the command that installs it, instead of not opening.
- **Text you typed stays:** a tab that went to sleep by itself could lose what was written in its fields.
- **Calls work with the default settings:** on Windows, voice and video calls could not connect on services without a relay of their own. Who prefers to hide the public IP address, even if some calls stop working, has a switch in `Settings → Privacy & security`.
- **Private windows:** resetting settings or clearing data there no longer touches, or pretends to touch, what belongs to the normal profile.
- **Clear browsing data clears all of it:** also the engine's own history, the visited sites of the statistics and, on Windows, text typed in forms.
- **Text typed in the browser's own pages:** on Windows, the engine kept searches and some vault fields (never passwords or card numbers) in a file of the profile. The first start of this version removes them.
- **Settings and tabs survive a damaged file:** one value that can't be read no longer costs all the others.
- **A sudden end on Windows:** the browser could close by itself while the computer was very busy.
- **No empty window** when a tab goes from a page of the browser to a website.
- **Downloads:** cancelling always works, another file with the same name is never replaced, and a pause no longer makes the download fail.
- **Linux and macOS:** shortcuts work while a frame of the page has the keyboard, and with Russian or Greek layouts. On macOS, `⌘C`, `⌘V` and the other usual keys have the menu that they need.

### Security
A review of the whole browser led to more than 30 corrections. The ones to know about:
- **Your scripts and the login helper** no longer hand anything to a website that it could misuse, and never run in the browser's own pages.
- **Updates** come only from the release page of this project, and each file is checked again right before it is used.
- **Passwords** are read one at a time, the vault closes after 5 minutes without use, and a copied password leaves the clipboard when the browser closes. On Linux a new vault key goes to the keyring of the system.
- **Private windows** refuse every permission that a site asks for, and on Linux keep their profile in memory only.
- **Permissions** count for one exact address, and the browser itself no longer fetches addresses inside your network because a page named them.
- **A downloaded program** is shown in its folder and not started by a click in the list.

---

## New contributors

Thank you to [@itsvoltre](https://github.com/itsvoltre), who proposed and first wrote the links that open in the background and the address in the corner, in [#7](https://github.com/Hansolox80/gunwale/pull/7); to [@hashcubed](https://github.com/hashcubed) for the Linux files for ARM64 ([#16](https://github.com/Hansolox80/gunwale/pull/16)); to [@ameeroz1995](https://github.com/ameeroz1995) for the first half of the fix for animated pages on Linux ([#15](https://github.com/Hansolox80/gunwale/pull/15)); and to [Nikhil Kumar](https://github.com/nikhil-s-archive) for the menu and the editing of bookmarks ([#12](https://github.com/Hansolox80/gunwale/pull/12)).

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
> **Requirement:** WebKitGTK 4.1 and OpenSSL 3. The `.deb` installs them; for the other files, [one command for your system](https://github.com/Hansolox80/gunwale#what-linux-needs) does.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.8_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.8_amd64.deb`). |
| `Gunwale-v1.0.0-beta.8-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.8-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.8-linux-x86_64` | Standalone release binary. |

### Linux (ARM64)
> **Requirement:** the same as above, on Ubuntu 24.04, Debian 13 or a system as new as those.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.8_arm64.deb` | Debian / Ubuntu package. |
| `Gunwale-v1.0.0-beta.8-linux-aarch64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.8-linux-aarch64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.8-linux-aarch64` | Standalone release binary. |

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
- On Linux computers with ARM64, *Update and restart* isn't there yet: download the new version from the release page.
- On Linux, films with copy protection (Netflix, Disney+, Prime Video) don't play: the web engine of the distributions has no Widevine.
- Google can refuse the sign-in of an account in browsers built on WebView2, whatever they do: see [Common questions](https://github.com/Hansolox80/gunwale#common-questions).
- On Linux, downloads use one connection and cannot be paused unless you retry them or use *Ask where to save*.
- Pasting a long text copied from a web page can take a few seconds in rich editors such as Gemini, and a whole article can hold the tab for much longer: the editor works through the formatting that comes with the text. On Windows it took no longer than in Microsoft Edge in our tests; on Linux it takes longer than on Windows. Plain text is much faster, for example after passing it through Notepad.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; sized sign-in popups keep it.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b8** fica do seu jeito, dos atalhos de teclado à Nova Aba. No Windows, instala e desinstala sem pedir permissão de administrador. Também corrige mais de cem defeitos.

- **Máquina do Tempo:** guarda cópias das páginas que você visita, só no seu computador, para comparar o que mudou, ler offline e recuperar textos, imagens e sessões de abas.
- **Netflix, YouTube e Google no Windows:** filmes protegidos tocam, os anúncios dos vídeos do YouTube são bloqueados e uma proteção nossa não faz mais o Google recusar o login em janela privada.
- **Downloads e chamadas no Windows:** um arquivo não fica mais parado em 0 B, e chamadas de voz e vídeo conectam com as configurações padrão.
- **Personalização:** 18 temas, densidade, barra lateral que abre com o ponteiro, atalhos que você muda, buscadores com palavra-chave e tudo em um arquivo para levar.
- **Menos RAM em repouso e tela cheia no Windows:** 20 segundos depois do último uso, o navegador devolve ao Windows a memória de que não precisa naquele momento, e os vídeos em tela cheia ocupam a tela toda.
-->

<!-- fr
**Gunwale 1.0-b8** s’adapte à vos goûts, des raccourcis clavier à la page Nouvel onglet. Sous Windows, il s’installe et se désinstalle sans droits d’administrateur. Cette version corrige aussi plus de cent défauts.

- **Machine à remonter le temps :** garde des copies des pages visitées, seulement sur votre ordinateur, pour voir ce qui a changé, les lire hors ligne et retrouver textes, images et sessions.
- **Netflix, YouTube et Google sous Windows :** les films protégés sont lus, les publicités des vidéos YouTube sont bloquées et une de nos protections ne fait plus refuser la connexion à Google en fenêtre privée.
- **Téléchargements et appels sous Windows :** un fichier ne reste plus bloqué à 0 octet, et les appels vocaux et vidéo aboutissent avec les réglages par défaut.
- **Personnalisation :** 18 thèmes, densité, barre latérale qui s’ouvre sous le pointeur, raccourcis modifiables, mots-clés de recherche et un fichier pour tout emporter.
- **Moins de RAM au repos et plein écran sous Windows :** 20 secondes après la dernière utilisation, le navigateur rend à Windows la mémoire dont il n’a pas besoin à ce moment-là, et les vidéos en plein écran occupent tout l’écran.
-->

<!-- ru
**Gunwale 1.0-b8** настраивается на ваш вкус: от сочетаний клавиш до новой вкладки. В Windows он устанавливается и удаляется без прав администратора. Исправлено больше ста ошибок.

- **Машина времени:** хранит копии посещённых страниц только на вашем компьютере: можно увидеть, что изменилось, читать без интернета и вернуть тексты, картинки и вкладки.
- **Netflix, YouTube и Google в Windows:** защищённые фильмы воспроизводятся, реклама в видео YouTube блокируется, а наша защита больше не мешает входить в Google в приватном окне.
- **Загрузки и звонки в Windows:** файл больше не застревает на 0 Б, а голосовые и видеозвонки соединяются со стандартными настройками.
- **Настройка внешнего вида:** 18 тем, плотность, боковая панель под указателем, свои сочетания клавиш, поиск по ключевому слову и один файл со всеми настройками.
- **Меньше памяти в покое и полный экран в Windows:** через 20 секунд после последнего использования браузер возвращает Windows память, которая ему сейчас не нужна, а видео в полноэкранном режиме занимает весь экран.
-->

<!-- tr
**Gunwale 1.0-b8**, klavye kısayollarından Yeni Sekme sayfasına kadar size uyar. Windows'ta yönetici izni istemeden kurulur ve kaldırılır. Yüzden fazla hatayı da düzeltir.

- **Zaman Makinesi:** ziyaret ettiğiniz sayfaların kopyalarını yalnızca bilgisayarınızda saklar. Nelerin değiştiğini görebilir, çevrimdışı okuyabilir, metinleri, resimleri ve oturumları kurtarabilirsiniz.
- **Windows'ta Netflix, YouTube ve Google:** korumalı filmler oynar, YouTube videolarındaki reklamlar engellenir ve bir korumamız artık Google'ın gizli pencerede oturum açmayı reddetmesine yol açmaz.
- **Windows'ta indirmeler ve aramalar:** dosyalar artık 0 B'de takılı kalmaz, sesli ve görüntülü aramalar varsayılan ayarlarla bağlanır.
- **Özelleştirme:** 18 tema, yoğunluk, işaretçiyle açılan kenar çubuğu, değiştirebileceğiniz kısayollar, anahtar kelimeli arama motorları ve hepsini taşımak için tek bir dosya.
- **Windows'ta boştayken daha az RAM ve gerçek tam ekran:** tarayıcı, son kullanımdan 20 saniye sonra o anda gerekmeyen belleği Windows'a geri verir, tam ekran videolar da ekranın tamamını kaplar.
-->
