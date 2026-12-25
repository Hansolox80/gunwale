# Gunwale 1.0-b6 — Keel (Open Sea)

**Gunwale 1.0-b6** updates itself when it opens, fixes the one-click update that failed on Windows, and closes every bug found in an independent hunt on 1.0-b5, among them two that closed the browser.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.6`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

> **Coming from 1.0-b4 or 1.0-b5 on Windows?** *Update and restart* can still fail this once, because the old version does the work. If it does, download the installer below and run it over your version: your tabs, passwords and settings stay.

---

## Highlights

### Updates
- **They install themselves:** Gunwale looks for a new version when it opens, checks the file and restarts into it with your tabs. If you are already using it, a small notice counts down 5 seconds with *Restart now* and *Apply on close*. It never restarts with text in a form, a sign-in window, a running download, sound or a private window. Turn it off in `Settings → About`.
- **The update that failed on Windows:** the updater was a copy of the program inside the profile, and Microsoft Defender removed that copy as suspicious. There is no copy any more.
- **Errors say what happened:** antivirus, permission refused, damaged file, program still open, or a short code, with the details in `update.log` in your profile. A version that fails goes back to the one you had and isn't tried again by itself.

### Crashes
- **Typing certain accents or emoji followed by `:`** in the address bar no longer closes the browser.
- **A `profiles.ini` of Firefox with unusual text** no longer closes it in *Import*.
- **A site icon with a broken address** no longer closes it either.

### Address bar
- **Passwords in addresses stay private:** `https://user:password@site` signs in as before, but the login no longer appears in the bar, the history, the statistics or the saved session. Old entries are cleaned.
- **Only searches are searched:** text such as `javascript:`, `data:` or an unknown `name:` shows an error page and no longer goes to the search engine.
- **A pasted address with line breaks** opens, instead of becoming a search.

### Downloads
- **A download that stops halfway says why:** it counts as failed, with the reason in words.
- **Safer names:** very long names with accents are cut correctly, links on the disk are not followed, and hidden characters that disguise the file type are removed.
- **A missing or protected downloads folder** shows a clear message.

### Pages
- **Repeated messages can be stopped:** from the third in a row on Linux, a page's message offers to stop more of them.
- **`Ctrl+Tab`, `Ctrl+Shift+Tab` and `Ctrl+W` always work,** also with a page that is stuck. Closing it also ends its process.
- **A redirect to a file on your computer,** or a page that crashes, shows the error page instead of loading for ever.
- **HTTPS-Only Mode lets you go on** when a site has no secure version. Windows showed a connection error without a way on, also in private windows, where the mode is on. A wrong address now says that no server was found.
- **A site that answers with an error and no page** says so on Windows, instead of *The connection was interrupted*.
- **Pages that failed to open** no longer enter the history and the statistics on Windows, and no longer change the title of a page you had visited.
- **A small window that a site opened** closes with the window it came from. On Windows it stayed after the browser closed, and on Linux after a private window did.
- **Links from other programs keep opening:** one that connected and said nothing, or left at once, could stop Gunwale from receiving them.

### Import, export and passwords
- **Files up to 16 MB:** bookmarks, settings and passwords over 4 MB were ignored without a word.
- **Password files without known columns** are refused with a message, and exported names, sites and notes can't run as formulas in a spreadsheet.

### Private windows
- **Scripts, styles and *Erase this profile*** can't be changed from a private window, where they changed your normal profile.
- **Opening Gunwale right after closing the last private window** works on Windows. The new window could close by itself.
- **The temporary folder of a private window** goes with it, also when a site had opened a small window.

---

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.6-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.6-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.6-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libsoup-3.0-0`). For MP4 video, also install `gstreamer1.0-libav`.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.6_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.6_amd64.deb`). |
| `Gunwale-v1.0.0-beta.6-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.6-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.6-linux-x86_64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.6-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.6-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.6-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.6-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

Gunwale has **no commercial signature yet** (a Microsoft Store release is planned). Two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.6-windows-x64-setup.exe --repo Hansolox80/gunwale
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
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.6-windows-x64-setup.exe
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
- Pasting more than 1 MB into a field of a website can still take a moment: that time belongs to the web engine.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; sized sign-in popups keep it.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b6** se atualiza sozinho ao abrir, conserta a atualização que falhava no Windows e corrige todos os erros de uma caça independente na 1.0-b5, entre eles dois que fechavam o navegador.

- **Atualização automática:** ao abrir, baixa a versão nova, confere o arquivo e reinicia com as suas abas. Nunca com texto em um formulário, download, som ou janela privada. Dá para desligar em Configurações.
- **A falha no Windows:** o Microsoft Defender removia a cópia que fazia a atualização. Essa cópia não existe mais, e os erros agora dizem o motivo.
- **Sem fechar sozinho:** certos acentos ou emojis seguidos de `:` na barra de endereço, e um `profiles.ini` com texto incomum, derrubavam o navegador.
- **Senhas em endereços ficam privadas:** `https://usuario:senha@site` continua entrando, mas o login não aparece mais na barra, no histórico nem na sessão.
- **Downloads honestos:** o que para no meio aparece como falha, com o motivo.
-->

<!-- fr
**Gunwale 1.0-b6** se met à jour tout seul à l'ouverture, répare la mise à jour qui échouait sous Windows et corrige tous les bugs trouvés par une recherche indépendante dans la 1.0-b5, dont deux qui fermaient le navigateur.

- **Mise à jour automatique :** à l'ouverture, il télécharge la nouvelle version, vérifie le fichier et redémarre avec vos onglets. Jamais avec du texte dans un formulaire, un téléchargement, du son ou une fenêtre privée. Vous pouvez la désactiver dans les Paramètres.
- **L'échec sous Windows :** Microsoft Defender supprimait la copie qui faisait la mise à jour. Cette copie n'existe plus, et les erreurs disent maintenant ce qui s'est passé.
- **Plus de fermeture soudaine :** certains accents ou emojis suivis de `:` dans la barre d'adresse, ou un `profiles.ini` au texte inhabituel, fermaient le navigateur.
- **Les mots de passe dans les adresses restent privés :** `https://utilisateur:motdepasse@site` connecte toujours, mais l'identifiant n'apparaît plus dans la barre, l'historique ou la session.
- **Des téléchargements honnêtes :** celui qui s'arrête à mi-chemin est marqué en échec, avec la raison.
-->
