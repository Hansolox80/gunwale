# Notas da release b8: seção "VirusTotal scans"

Cole antes de `## Verify Your Download`. Placar lido em 28/12/2026; confira os links antes.

---

## VirusTotal scans

All 16 files of this release were checked on VirusTotal. **13 have no detections and 3 have some** (read on 2026-12-28):

| File | Detections | Flagged by |
|------|-----------:|------------|
| [`gunwale-v1.0.0-beta.8-windows-x64-setup.exe`](https://www.virustotal.com/gui/file/352fa31834608540775267e76d8c40cf0f6b4e130a278d7b880c411d56096e14) | 3/70 | Microsoft (`Trojan:Win32/Wacatac.B!ml`), SecureAge (`Malicious`), Trapmine (`Malicious.moderate.ml.score`) |
| [`gunwale-v1.0.0-beta.8-windows-x64.exe`](https://www.virustotal.com/gui/file/eddeec17b8e1c33fe0d697eaf0eab0299245228319d8270660c81531aa20be7f) | 2/70 | SecureAge (`Malicious`), Trapmine (`Malicious.moderate.ml.score`) |
| [`Gunwale-v1.0.0-beta.8-macos-arm64.dmg`](https://www.virustotal.com/gui/file/620e03c4b95e799d0ec444f22964c49c6f361037cce8904cfd3f697bae8a388c) | 1/62 | Microsoft (`Trojan:Script/Wacatac.C!ml`) |
| [`gunwale-v1.0.0-beta.8-linux-x86_64`](https://www.virustotal.com/gui/file/af94a380634307fb2cf0b70aabbdd364a6c5ade21c01f772aa10275981e7d2a5) | 0/57 | none |

The reports of the other 12 files are in the [README](https://github.com/Hansolox80/gunwale#security-scans).

These are generic names and scores of automatic models, which often flag new programs without a commercial signature. We believe that they are false positives; none of the three companies has confirmed it yet. The installer had 2 detections when it came out, and Microsoft was added in a later analysis. Counts can change again, so the links have the last word.

You don't have to take our word for it: the code is public, GitHub Actions built every file, and the two checks below tell you that yours is the same one. A version signed by Microsoft, through the Microsoft Store, was submitted and isn't out yet.
