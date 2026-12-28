# Falso positivo: Trapmine

- **Onde:** e-mail para `fp@trapmine.com`. Não há formulário: é o contato que o [VirusTotal lista](https://docs.virustotal.com/docs/false-positive-contacts) para a Trapmine, lido em 28/12/2026. Não testei se o endereço recebe.
- **Detecção:** `Malicious.moderate.ml.score`, nos dois `.exe`
- Mande os links em vez de anexar os `.exe`, que filtros de e-mail costumam barrar.

---

Subject: False positive report: Gunwale 1.0.0-beta.8 (open-source browser)

Hello,

I am the developer of Gunwale, a free and open-source (MIT) web browser written in Rust. On VirusTotal, Trapmine detects two of its Windows files as "Malicious.moderate.ml.score". I believe that these are false positives of the machine-learning model and ask you to review them.

Files of version 1.0.0-beta.8:

1. gunwale-v1.0.0-beta.8-windows-x64-setup.exe (NSIS installer, 2,843,114 bytes)
   SHA-256: 352fa31834608540775267e76d8c40cf0f6b4e130a278d7b880c411d56096e14
   Download: https://github.com/Hansolox80/gunwale/releases/download/v1.0.0-beta.8/gunwale-v1.0.0-beta.8-windows-x64-setup.exe
   VirusTotal: https://www.virustotal.com/gui/file/352fa31834608540775267e76d8c40cf0f6b4e130a278d7b880c411d56096e14

2. gunwale-v1.0.0-beta.8-windows-x64.exe (the program, 7,030,784 bytes)
   SHA-256: eddeec17b8e1c33fe0d697eaf0eab0299245228319d8270660c81531aa20be7f
   Download: https://github.com/Hansolox80/gunwale/releases/download/v1.0.0-beta.8/gunwale-v1.0.0-beta.8-windows-x64.exe
   VirusTotal: https://www.virustotal.com/gui/file/eddeec17b8e1c33fe0d697eaf0eab0299245228319d8270660c81531aa20be7f

Release: https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta.8
Source code: https://github.com/Hansolox80/gunwale

Gunwale shows websites with Microsoft Edge WebView2, downloads files, keeps an optional encrypted password vault on the computer, and updates itself from the releases of the repository above. An automatic model may read that combination, in a new program without a commercial signature, as suspicious.

Both files were built in public by GitHub Actions from the tagged source code. The release has SHA256SUMS.txt and a build attestation for each file (gh attestation verify <file> --repo Hansolox80/gunwale). The installer is compressed by NSIS itself (LZMA); the program has no packer.

Could you tell me the result, or what in the files raises the score? If something in them should change, I would like to know.

Thank you.
