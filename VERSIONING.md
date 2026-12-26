# Gunwale Versioning Guide

Gunwale uses a **commercial-style display version paired with a nautical codename**, backed strictly by **SemVer 2.0.0** underneath so `Cargo.toml`, Git tags, CI/CD release workflows, and the built-in update checker (`src/updater.rs`) remain 100% standard and deterministic.

---

## Update Channels

| Channel | Purpose | GitHub Release Flag | Display Example |
|---------|---------|---------------------|-----------------|
| **Harbor** *(Stable)* | Tested, day-to-day releases. | *Latest* (not pre-release) | `Gunwale 1.0 — Keel` |
| **Open Sea** *(Beta / RC)* | New features and testing before a Harbor release. | *Pre-release* | `Gunwale 1.0-b7.1 — Keel` |
| **Storm** *(Experimental / Nightly — planned)* | Fast continuous-integration builds for testing bleeding-edge work. | *Pre-release* (future) | — |

---

## Display Name vs. Technical SemVer Mapping

`Cargo.toml` and Git tags always use strict SemVer. The friendly label (`1.0-b7.1 — Keel`) and channel name (**Harbor** / **Open Sea**) are presentation labels used in the UI and GitHub Release titles.

| Channel | Display Name (UI / Release Title) | `Cargo.toml` | Git Tag | GitHub Pre-release |
|---------|-----------------------------------|--------------|---------|--------------------|
| **Open Sea** *(Beta)* | `Gunwale 1.0-b7.1 — Keel` | `1.0.0-beta.7.1` | `v1.0.0-beta.7.1` | Yes |
| **Open Sea** *(RC)* | `Gunwale 1.0-rc1 — Keel` | `1.0.0-rc.1` | `v1.0.0-rc.1` | Yes |
| **Harbor** *(Stable)* | `Gunwale 1.0 — Keel` | `1.0.0` | `v1.0.0` | No (*Latest*) |
| **Harbor** *(Patch)* | `Gunwale 1.0.1 — Keel` | `1.0.1` | `v1.0.1` | No |
| **Open Sea** *(Next minor)* | `Gunwale 1.1-b1 — Bowline` | `1.1.0-beta.1` | `v1.1.0-beta.1` | Yes |
| **Harbor** *(Stable)* | `Gunwale 1.1 — Bowline` | `1.1.0` | `v1.1.0` | No |

---

## Mandatory Technical Rules

1. **Always use a dot before the pre-release number in SemVer:** write `beta.1`, `beta.2`, `beta.10`, `rc.1` (never `beta1` or `beta2`), ensuring numeric sorting works identically in Cargo and `src/updater.rs`.
2. **Strict precedence order:**
   ```text
   1.0.0-beta.1 < 1.0.0-beta.2 < 1.0.0-beta.10 < 1.0.0-rc.1 < 1.0.0 < 1.0.1 < 1.1.0-beta.1 < 1.1.0
   ```
3. **SemVer is the single source of truth for automation:**
   - `Cargo.toml` `version` and Git tags (`vX.Y.Z` or `vX.Y.Z-prerelease`) **never** include spaces, codenames, or channel words.
   - `src/branding.rs` reads `APP_VERSION` directly from `env!("CARGO_PKG_VERSION")`.
   - Friendly names (`1.0-b2 — Keel`) and channel labels (**Harbor** / **Open Sea**) are presentation-only.
   - Display pre-release versions always use the **hyphenated** short form (`1.0-b2`, `1.0-rc1`, `1.1-b1`), matching `branding::format_display_version` in `src/branding.rs` and kept consistent across `README.md`, `CLAUDE.md`, `design.md`, and `VERSIONING.md`.
4. **Release flags match the channel:**
   - **Harbor** releases (`X.Y.Z`) are published as **Latest** (`prerelease: false`).
   - **Open Sea** releases (`X.Y.Z-beta.N`, `X.Y.Z-rc.N`) are published as **Pre-release** (`prerelease: true`).

---

## Planned Nautical Codenames

| Minor / Major Line | Codename | Meaning |
|--------------------|----------|---------|
| `1.0` | **Keel** | Structural foundation of the browser |
| `1.1` | **Bowline** | Classic, reliable knot |
| `1.2` | **Starboard** | Right side of a ship looking forward |
| `1.3` | **Compass** | Navigation and orientation |
| `2.0` | **Galleon** *(or **Armada**)* | Reserved for major architecture shifts (e.g. native UI overhaul) |

---

## Quick Release Checklist

1. **Verify branch & checks:** ensure `main` is clean and green (`cargo clippy --all-targets -- -D warnings`, `cargo test`, `node --check`).
2. **Confirm identity in `src/branding.rs`:** verify `APP_NAME`, `REPO_OWNER`, `REPO_NAME`, and `APP_VERSION` (read from `Cargo.toml`).
3. **Bump `Cargo.toml`:**
   - For an *Open Sea* build: set `version = "X.Y.Z-beta.N"` (or `rc.N`).
   - To promote *Open Sea → Harbor*: drop the `-beta.N` / `-rc.N` suffix so `version = "X.Y.Z"`.
4. **Update documentation:** reflect the new version/codename in `README.md` (and `VERSIONING.md` if a new codename is introduced), and write `packaging/release-notes.md`: the first line is the release title, the rest is its text. The update card of older versions reads its first paragraph and the first item of each highlights group, and `cargo test` fails while the file is about another version.
5. **Commit, tag, and push:**
   ```sh
   git tag vX.Y.Z[-prerelease]
   git push origin main vX.Y.Z[-prerelease]
   ```
6. **Verify the GitHub Release:**
   - Confirm the release title follows `Gunwale X.Y[-bN|-rcN] — <Codename> (<Channel>)`.
   - Confirm the *Pre-release* flag matches the channel (**Open Sea** = checked, **Harbor** = unchecked / *Latest*).
   - Confirm all platform binaries/installers and `SHA256SUMS.txt` are attached and checksums verify cleanly.
   - Confirm the attestations: `gh attestation verify <file> --repo Hansolox80/gunwale`.
