# Security policy

Gunwale opens untrusted websites, updates itself and can keep passwords, so a security problem
is worth reporting even when you are not sure about it.

## Supported versions

Gunwale is in the **Open Sea** channel (beta). Fixes go into the newest version only: there are no
patches for older betas, and the browser offers the update by itself.

| Version | Supported |
|---------|-----------|
| The newest `1.0-b*` in [Releases](https://github.com/Hansolox80/gunwale/releases) | Yes |
| Older `1.0-b*` | No, update first |
| A build from `main` | Yes, say which commit |
| The copy from the Microsoft Store | Yes, it is updated through the Store |

When the first **Harbor** (stable) version is out, this table will say for how long it gets fixes.

## Report a vulnerability

**Never open a public issue, pull request or discussion for a security problem.**

Use a private report: [**Report a vulnerability**](https://github.com/Hansolox80/gunwale/security/advisories/new)
(the *Security* tab of the repository, *Advisories*). Only the maintainer sees it, and the
conversation about the fix stays there too.

A useful report has:

- the version (Settings, About) and how it was installed: installer, portable, Microsoft Store,
  `.deb`, AppImage or `.dmg`;
- the operating system and the version of its web engine (WebView2, WebKitGTK or macOS);
- the steps, or a page or file that shows the problem;
- what someone could do with it.

Use a test profile with made-up data. Leave out real passwords, cookies and browsing history.

## What to expect

| When | What |
|------|------|
| Within 3 days | An answer that says the report arrived |
| Within 10 days | Whether it is confirmed, and how serious it is |
| Within 30 days | A fix for serious problems, or a date for it |

One person maintains Gunwale in their free time, so these are goals and not a contract. The advisory is
published after the fix is out, with credit to you unless you prefer none. There is no bug bounty.

## In scope

| Part | Examples |
|------|----------|
| Browser and its pages | A website that reaches a command of the top bar or of an internal page (`src/ipc.rs`), opens an internal page as its own, or leaves its tab |
| Private windows | History, cookies, downloads or passwords that stay on the disk after the window closed, or that cross to the normal profile |
| Updates | A file that is installed without matching `SHA256SUMS.txt`, a downgrade, a way to replace the update while it waits |
| Local vault | Passwords, cards or documents that can be read without the key of the system (DPAPI on Windows, Secret Service on Linux), or that a wrong site gets from autofill |
| Ad and tracker blocker | A filter list or a page that runs code, stops the browser or reads files |
| Installers and packages | More rights than needed, files or keys that another user can change, the MSIX package of the Microsoft Store |
| Website, [gunwale.site](https://gunwale.site) | A download link that leads to a file which isn't ours, a script of somebody else in a page |

## Out of scope

- Problems of the web engine itself. Gunwale uses the one of your system, so report them to
  [Microsoft](https://msrc.microsoft.com/) (WebView2), [WebKit](https://webkit.org/security-policy/)
  (WebKitGTK) or [Apple](https://support.apple.com/102549) (WKWebView). If Gunwale makes such a problem
  worse, that part is in scope.
- Someone who already controls your user account or your computer.
- An advertisement or tracker that isn't blocked: that is a normal
  [issue](https://github.com/Hansolox80/gunwale/issues/new/choose).
- The warning of Windows about an unknown publisher. The Windows files are not signed yet; each release
  has checksums and a build attestation: `gh attestation verify <file> --repo Hansolox80/gunwale`.
- An antivirus that flags a file of a release whose checksum matches. That is no secret: see below.

## Scans of each release

From `1.0-b8` on, every file of a release is checked on [VirusTotal](https://www.virustotal.com), and the
reports are linked in the release notes and in the [README](README.md#security-scans).

- **Detections are shown, not hidden:** the count, the engine and the name that it gave. A count can change
  after the release, so the link has the last word.
- **A clean report proves little,** and so does a detection by an automatic model alone. What ties a file to
  this code is its checksum in `SHA256SUMS.txt` and its build attestation.
- **If your antivirus flags a file,** compare its checksum first. When it matches, tell us the antivirus, the
  name of the detection and the file in [issue #19](https://github.com/Hansolox80/gunwale/issues/19). When it
  **doesn't** match, don't open the file, and send a private report as above: say where you got it.
