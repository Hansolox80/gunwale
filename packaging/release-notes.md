# Gunwale 1.0-b4 — Keel (Open Sea)

**Gunwale 1.0-b4** updates itself with one click, stops showing *No connection* when you only reloaded quickly, and fixes Energy Saver on laptops that are plugged in. It also uses less memory on Linux, and every file now carries proof of where it was built.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.4`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

> **Coming from 1.0-b3?** Download this version by hand one last time and install it over the old one. Your data stays. The next versions arrive with one click.

---

## Highlights

### Updates
- **Update and restart with one click:** Gunwale downloads the right file for your system, checks it, installs it and opens your tabs, groups and drafts again.
- **A way back:** if a new version doesn't start, the previous one returns by itself.
- **Checked before it is used:** a file whose SHA-256 isn't the one in `SHA256SUMS.txt` is deleted and never opened.
- **The daily check really happens:** it was planned only once, at start, so a browser that stayed open never looked again. Versions from Open Sea now look on Open Sea.
- **Readable news:** a short summary in Settings, with a link to the full notes.

### Navigation
- **No more false "No connection":** reloading several times or going back and forward quickly no longer opens the error page. Loads you cancelled or replaced are not errors.

### Energy Saver
- **The charger is noticed at once:** the two battery modes turn off the moment you plug in, also with a low battery. A computer without a battery is never "on battery".

### Memory
- **Less memory on Linux without a graphics card:** an idle New Tab went from `210 MB` to `163 MB` and ten tabs from `524 MB` to `488 MB`. WebGL still works.
- **Long sessions in one tab stay light on Linux:** 48 page changes added `186 MB` before, now less than `20 MB`. Back and Forward are as fast as they were.
- **Memory goes back to the system** after you close tabs and panels on Linux. On every system, the ad-block rules leave memory when no site is open.

### Security
- **Proof of where each file was built:** all downloads carry a signed GitHub attestation, and you can check it with one command.
- **Private windows leave nothing in the temporary folder** when you sign out or the system ends the program. After a crash, the next start cleans up.
- **Only you can open your profile** on Linux and macOS, including profiles made by older versions.

### Fixes
- **Tab groups come back** after you restart the browser.
- **Custom theme:** *Export* saves the file and stays in Settings.
- **Downloads:** the popover shows your recent downloads right after a restart.
- **No tooltip over open popovers**, menus or tab cards.
- **Windows:** opening the browser right after closing it waits for the profile instead of failing.
- **Removed:** the `Ctrl+Shift+E` shortcut for a side panel that never existed.

---

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.4-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.4-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.4-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libsoup-3.0-0`). For MP4 video, also install `gstreamer1.0-libav`.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.4_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.4_amd64.deb`). |
| `Gunwale-v1.0.0-beta.4-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.4-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.4-linux-x86_64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.4-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.4-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.4-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.4-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

Gunwale has **no commercial signature yet** (a Microsoft Store release is planned). Two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.4-windows-x64-setup.exe --repo Hansolox80/gunwale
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
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.4-windows-x64-setup.exe
```

### Install Warnings on First Run
- **Windows SmartScreen:** *Windows protected your PC* → **More info → Run anyway** (*Mais informações → Executar assim mesmo*).
- **macOS Gatekeeper:** move the app to Applications and run `xattr -cr /Applications/Gunwale.app` once.

---

## Known Beta Limitations
- Installers and binaries have no commercial signature, so Windows SmartScreen, macOS Gatekeeper or an antivirus may show a warning.
- macOS builds pass compilation, lint and automated tests, but have not yet been tested by hand on physical macOS hardware. That includes the one-click update there.
- On macOS, WebKit has no way to send the Global Privacy Control and Do Not Track headers, and the vault key is kept in a protected file.
- On Linux, WebKitGTK accepts at most 150,000 ad-block rules. The rest of a larger set is ignored.
- On Linux, downloads use one connection and cannot be paused unless you retry them or use *Ask where to save*.
- Pasting more than 1 MB into a field of a website can still take a moment: that time belongs to the web engine.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; sized sign-in popups keep it.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b4** se atualiza com um clique, não mostra mais *Sem conexão* quando você só recarregou rápido e corrige a Economia de energia em notebooks na tomada. Também usa menos memória no Linux, e cada arquivo agora traz a prova de onde foi gerado.

- **Atualizar e reiniciar com um clique:** o Gunwale baixa o arquivo certo para o seu sistema, confere, instala e abre de novo suas abas, grupos e rascunhos.
- **Fim do falso "Sem conexão":** recarregar várias vezes ou voltar e avançar rápido não abre mais a página de erro.
- **O carregador é percebido na hora:** os dois modos de bateria desligam assim que você conecta o cabo, mesmo com pouca carga.
- **Menos memória no Linux sem placa de vídeo:** uma Nova aba parada foi de `210 MB` para `163 MB`, e dez abas, de `524 MB` para `488 MB`.
- **Prova de onde cada arquivo foi gerado:** todos os downloads têm um atestado assinado do GitHub, que você confere com um comando.
-->
