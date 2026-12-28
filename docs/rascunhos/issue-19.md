# Comentário para a issue 19

Não fecha a issue. Placar lido em 28/12/2026; confira os links antes. Dois pontos corrigem a sua resposta anterior, de propósito:

- Ela dizia que nenhuma detecção tinha nome de família. A da Microsoft no instalador da b8 tem (`Wacatac`), com o final `!ml`.
- Ela dizia que a assinatura resolve os avisos "at the root". A assinatura da Store vale para a cópia da Store; os arquivos do GitHub continuam sem assinatura.

---

As promised, here are the scans of `1.0-b8`. All 16 files were checked on VirusTotal: 13 have no detections and 3 have some.

- [Windows installer](https://www.virustotal.com/gui/file/352fa31834608540775267e76d8c40cf0f6b4e130a278d7b880c411d56096e14): 3/70. Microsoft `Trojan:Win32/Wacatac.B!ml`, SecureAge `Malicious`, Trapmine `Malicious.moderate.ml.score`
- [Windows program](https://www.virustotal.com/gui/file/eddeec17b8e1c33fe0d697eaf0eab0299245228319d8270660c81531aa20be7f): 2/70. SecureAge and Trapmine, as above
- [macOS arm64 .dmg](https://www.virustotal.com/gui/file/620e03c4b95e799d0ec444f22964c49c6f361037cce8904cfd3f697bae8a388c): 1/62. Microsoft `Trojan:Script/Wacatac.C!ml`
- [Linux x86_64 program](https://www.virustotal.com/gui/file/af94a380634307fb2cf0b70aabbdd364a6c5ade21c01f772aa10275981e7d2a5): 0/57

The [README](https://github.com/Hansolox80/gunwale#security-scans) has the report of every file.

**What these detections are:** a generic label or the score of an automatic model. The `!ml` at the end of Microsoft's names stands for machine learning. New programs without a commercial signature get them often, and I believe that these are false positives.

**What they are not:** a proven problem, or a proven all-clear. No vendor has confirmed a false positive yet, and I won't call it settled before that. Microsoft was not on the list of the installer when b8 came out and was added in a later analysis, so Defender may warn about it.

**To check your own file:** compare it with `SHA256SUMS.txt` of the [release](https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta.8), or run `gh attestation verify <file> --repo Hansolox80/gunwale`, which shows that GitHub Actions built it from the public code. If the checksum doesn't match, don't open the file, and tell me where you got it.

**Microsoft Store:** the package was submitted and isn't out yet. That copy will be signed by Microsoft. The files here on GitHub stay unsigned for now, so they can still bring up a warning.

@a2004gui, thank you for reporting this and for the screenshots, and @DeadLyBro and @RTantrumR for helping to look into it. If your antivirus still flags `1.0-b8`, the name of the detection and of the file would help me with the report to the vendor.

I'm leaving this open until the Store version is out.
