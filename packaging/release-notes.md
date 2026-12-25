# Gunwale 1.0-b5 — Keel (Open Sea)

**Gunwale 1.0-b5** answers faster: tabs, popovers and downloads no longer keep you waiting, and the address bar completes the sites you visit. It also fixes the Downloads popover that froze in 1.0-b4 and uses every ad-block rule on Linux.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.5`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

> **Coming from 1.0-b4?** Open `Settings → About` and choose **Update and restart**. Your tabs, groups and drafts come back.

---

## Highlights

### Speed
- **Changing tabs on Windows:** the page you leave stays on screen until the next one is drawn, without the wait and the black flash of 1.0-b4.
- **Popovers open with the click:** Downloads, the shield, bookmarks and tab search get ready while the pointer rests on their button. Nothing extra stays in memory.
- **The ad blocker no longer holds the window:** its rules load in the background.

### Address bar
- **Addresses complete themselves:** type the first letters of a site you visit often and press Enter. Backspace gives up, and accents, input methods and pasted text are never interrupted. It uses only the history and bookmarks on your computer.
- **Suggestions arrive with each key**, without a delay.

### Downloads
- **They start sooner:** the first answer of the server already brings the file, instead of three requests before the first byte.
- **No more failures after one minute:** a long download from a server that can't resume used to stop at 60 seconds.
- **The popover works again:** in 1.0-b4 it could stay at `0 B`, and the X of a row did nothing until you opened it again.

### Linux
- **Every ad-block rule counts:** sets with more than 150,000 rules are split into several lists, and the exceptions work in all of them. Memory stays the same.
- **Lighter and faster to open without a graphics card:** the graphics driver loads only for pages that draw with it. Five tabs took 253 MB instead of 335 MB, and the window was ready in 0.3 s instead of 0.8 s.
- **Choose file always answers:** folders can be picked, *All files* is always offered, and the field no longer goes dead on desktops without a file dialog of their own.
- **Closing cleans up:** the folder of the last private window and the unfinished file of a stopped download no longer stay behind.

### Windows
- **No administrator rights by accident:** the installer opened the browser as administrator at the end. Its processes then sat apart in the Task Manager, links from other programs didn't reach the window, and *Choose file* on a website opened nothing. Gunwale now starts with your normal rights.

### Everywhere
- **Blocked addresses say so:** a port that browsers block for security shows a clear message instead of an empty page.
- **A click answers at once:** the progress bar and the Stop button appear when a page is asked for, not when a slow site finally answers.
- **Stop and reload work from the first moment,** also before a new tab has shown anything.
- **The Memory Saver button and Settings** show the new number of sleeping tabs at once.

### macOS
- **Folder and save dialogs open,** and pages that fail to load show the error page. Not yet tried on a real Mac.

---

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.5-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.5-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.5-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libsoup-3.0-0`). For MP4 video, also install `gstreamer1.0-libav`.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.5_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.5_amd64.deb`). |
| `Gunwale-v1.0.0-beta.5-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.5-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.5-linux-x86_64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.5-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.5-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.5-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.5-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

Gunwale has **no commercial signature yet** (a Microsoft Store release is planned). Two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.5-windows-x64-setup.exe --repo Hansolox80/gunwale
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
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.5-windows-x64-setup.exe
```

### Install Warnings on First Run
- **Windows SmartScreen:** *Windows protected your PC* → **More info → Run anyway** (*Mais informações → Executar assim mesmo*).
- **macOS Gatekeeper:** move the app to Applications and run `xattr -cr /Applications/Gunwale.app` once.

---

## Known Beta Limitations
- Installers and binaries have no commercial signature, so Windows SmartScreen, macOS Gatekeeper or an antivirus may show a warning.
- macOS builds pass compilation, lint and automated tests, but have not yet been tested by hand on physical macOS hardware. That includes the one-click update there.
- On macOS, WebKit has no way to send the Global Privacy Control and Do Not Track headers, and the vault key is kept in a protected file.
- On Linux, downloads use one connection and cannot be paused unless you retry them or use *Ask where to save*.
- Pasting more than 1 MB into a field of a website can still take a moment: that time belongs to the web engine.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; sized sign-in popups keep it.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b5** responde mais rápido: abas, painéis e downloads não fazem mais você esperar, e a barra de endereço completa os sites que você visita. Também conserta o painel de Downloads que travava na 1.0-b4 e usa todas as regras do bloqueador no Linux.

- **Troca de abas no Windows:** a página que sai fica na tela até a próxima estar desenhada, sem a espera e o piscar preto da 1.0-b4.
- **Endereços se completam sozinhos:** digite as primeiras letras de um site que você visita e aperte Enter. Só usa o histórico e os favoritos do seu computador.
- **Downloads começam antes:** a primeira resposta do servidor já traz o arquivo, em vez de três pedidos até o primeiro byte.
- **O painel de Downloads volta a funcionar:** na 1.0-b4 ele podia ficar parado em `0 B`, e o X de um item não fazia nada.
- **Todas as regras do bloqueador no Linux:** conjuntos com mais de 150 mil regras são divididos em várias listas, com a mesma memória.
-->

<!-- fr
**Gunwale 1.0-b5** répond plus vite : onglets, panneaux et téléchargements ne vous font plus attendre, et la barre d'adresse complète les sites que vous visitez. Il répare aussi le panneau Téléchargements qui se figeait dans la 1.0-b4 et utilise toutes les règles du bloqueur sous Linux.

- **Changement d'onglet sous Windows :** la page que vous quittez reste affichée jusqu'à ce que la suivante soit dessinée, sans l'attente ni le flash noir de la 1.0-b4.
- **Les adresses se complètent seules :** tapez les premières lettres d'un site que vous visitez, puis Entrée. Seuls l'historique et les favoris de votre ordinateur sont utilisés.
- **Les téléchargements démarrent plus tôt :** la première réponse du serveur apporte déjà le fichier, au lieu de trois requêtes avant le premier octet.
- **Le panneau Téléchargements refonctionne :** dans la 1.0-b4, il pouvait rester à `0 B`, et le X d'une ligne ne faisait rien.
- **Toutes les règles du bloqueur sous Linux :** les ensembles de plus de 150 000 règles sont répartis en plusieurs listes, avec la même mémoire.
-->
