# Falso positivo: Microsoft

- **Onde:** <https://www.microsoft.com/en-us/wdsi/filesubmission> (página oficial, abriu em 28/12/2026)
- **Tipo de envio:** *Software developer*. Entrar com a conta é opcional, e permite acompanhar o resultado.
- **São dois envios**, um por arquivo. Em *What do you believe this file is?*, escolha *Incorrectly detected as malware/malicious*.
- **Prioridade:** o instalador. É o arquivo mais baixado da release, e a detecção é a do Defender.
- O campo *Additional information* aceita até 1.900 caracteres; os textos abaixo cabem.
- O formulário pede também produto e versão das definições. Preencha com o que o seu Defender mostrar; se ele não detectar nada aí, diga que a detecção veio do VirusTotal.

## Envio 1: instalador do Windows

- **File:** `gunwale-v1.0.0-beta.8-windows-x64-setup.exe` (2,843,114 bytes)
- **Detection name:** `Trojan:Win32/Wacatac.B!ml`

---

I am the developer of Gunwale, a free and open-source (MIT) web browser written in Rust. The installer of version 1.0.0-beta.8 is detected as Trojan:Win32/Wacatac.B!ml. I believe that this is a false positive and ask you to review it.

File: gunwale-v1.0.0-beta.8-windows-x64-setup.exe
SHA-256: 352fa31834608540775267e76d8c40cf0f6b4e130a278d7b880c411d56096e14
Download: https://github.com/Hansolox80/gunwale/releases/download/v1.0.0-beta.8/gunwale-v1.0.0-beta.8-windows-x64-setup.exe
Release: https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta.8
Source code: https://github.com/Hansolox80/gunwale
VirusTotal: https://www.virustotal.com/gui/file/352fa31834608540775267e76d8c40cf0f6b4e130a278d7b880c411d56096e14

What the file is: an NSIS installer. It installs the browser for the current user, adds shortcuts and an uninstaller, and can register the browser with Windows. The browser shows websites with Microsoft Edge WebView2, downloads files, keeps an optional encrypted password vault on the computer, and updates itself from the releases of the repository above.

How it was built: in public, by GitHub Actions, from the tagged source code. The release has SHA256SUMS.txt and a build attestation for each file (gh attestation verify <file> --repo Hansolox80/gunwale). The installer is compressed by NSIS itself (LZMA), the program inside has no packer, and neither has a commercial code signature yet.

The detection was not in the first VirusTotal analysis of this same file and appeared in a later one, on 2026-12-28.

## Envio 2: imagem de disco do macOS

- **File:** `Gunwale-v1.0.0-beta.8-macos-arm64.dmg` (4,602,353 bytes)
- **Detection name:** `Trojan:Script/Wacatac.C!ml`

---

I am the developer of Gunwale, a free and open-source (MIT) web browser written in Rust. The macOS disk image of version 1.0.0-beta.8 is detected as Trojan:Script/Wacatac.C!ml. I believe that this is a false positive and ask you to review it.

File: Gunwale-v1.0.0-beta.8-macos-arm64.dmg
SHA-256: 620e03c4b95e799d0ec444f22964c49c6f361037cce8904cfd3f697bae8a388c
Download: https://github.com/Hansolox80/gunwale/releases/download/v1.0.0-beta.8/Gunwale-v1.0.0-beta.8-macos-arm64.dmg
Release: https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta.8
Source code: https://github.com/Hansolox80/gunwale
VirusTotal: https://www.virustotal.com/gui/file/620e03c4b95e799d0ec444f22964c49c6f361037cce8904cfd3f697bae8a388c

What the file is: a disk image with Gunwale.app for Apple Silicon, which shows websites with the WKWebView of macOS. The .zip with the app for the same processor, from the same release, has no detections.

How it was built: in public, by GitHub Actions, from the tagged source code. The release has SHA256SUMS.txt and a build attestation for each file. The app has no Apple Developer ID signature yet.
