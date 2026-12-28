# Microsoft Store

The Store signs the package after the certification, so nothing here needs a certificate.

## Build the package

On Windows, with the Windows SDK:

```powershell
packaging\windows\make_msix.ps1            # compiles with --features store, writes dist\*-store.msix
packaging\windows\make_msix.ps1 -Unpacked  # also leaves a folder to try before sending
```

Or run the **Microsoft Store package** workflow on GitHub and download `store-msix-x64`.

To try it, turn on Developer Mode in Windows, run the `Add-AppxPackage -Register` command that the script prints, and remove it later in Settings > Installed apps. Check at least:

- Settings > About says that the Store manages the updates.
- Windows offers the browser in Settings > Default apps, and a link from another program opens in it.
- "Start with Windows" turns on and off, also from the Task Manager.
- The Time Machine saves a page, shows it again after a restart, and an export lands in the downloads folder.
- The profile is in `%LOCALAPPDATA%\Packages\AbstraktAgencia.Gunwale_*\LocalState`.

The Windows App Certification Kit (part of the SDK) runs the technical checks of the Store beforehand.

## Partner Center

| Field | Value |
| --- | --- |
| Package/Identity/Name | `AbstraktAgencia.Gunwale` |
| Package/Identity/Publisher | `CN=306DA842-4463-4E3F-B513-76E8239B2EFC` |
| PublisherDisplayName | `Abstrakt Agencia` |
| Website | `https://gunwale.site` (online, HTTPS) |
| Privacy policy | `https://gunwale.site/privacy` (online, HTTPS) |

Partner Center asks why the package needs `runFullTrust`. An answer that fits:

> Gunwale is a classic Win32 desktop web browser written in Rust. It needs runFullTrust to run as a desktop program: it hosts the Microsoft Edge WebView2 Runtime in its own window and saves downloads in the folder that the person chooses.

The package of `1.0-b7.1` (`1.0.371.0`) was submitted to the Store. To send `1.0-b8` (`1.0.380.0`) after it:

1. Wait until that submission is published, or cancel it: Partner Center takes one at a time.
2. Build the package from the tag of the version and check the list above again.
3. Start an update of the app in Partner Center, replace the package under **Packages** and write what is new. The other pages keep their answers.

The Store refuses a package whose version is not higher than the published one. `make_msix.ps1` makes the four numbers from `Cargo.toml`.

## Checklist for the submission

What Partner Center holds today can't be seen from this repository: look there before you type something again. The rules are the ones of Microsoft's pages on 2026-12-28.

### Ready here

- [x] Identity, publisher and display name in `AppxManifest.xml`, as in the table above.
- [x] Package of `1.0-b8` built by the **Microsoft Store package** workflow for the tag `v1.0.0-beta.8` (`1.0.380.0`, green). Artifacts of a run expire: build it again if it is gone.
- [x] Website and privacy policy online, in the table above. The policy names the Store version.
- [x] Answer for `runFullTrust`, above.
- [x] Listing texts in English and Portuguese: [loja-textos.md](../../docs/rascunhos/loja-textos.md).

### Still to make

- [ ] **Screenshots.** One is required, four or more are suggested and ten is the most, as `.png` of [1366 x 768 or larger](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/screenshots-and-images). The ones in `docs/screenshots` are 1280 x 851 and older than `1.0-b8`: they can't be used. Take them in 1920 x 1080 from the Store build, with an empty profile (`MB_PROFILE_DIR`) and pages that are ours or free to show:
  1. New Tab page, default theme
  2. A page with the vertical sidebar and tab groups
  3. Split View
  4. The shield, with the ad blocker
  5. Time Machine, two copies side by side
  6. Settings, themes

  Take 1, 4 and 6 in Portuguese too for that listing.
- [ ] **Store logo,** 300 x 300 `.png`: strongly recommended. Without it the Store uses the picture of the package. The 16:9 picture (1920 x 1080, no text) is recommended too.
- [ ] **The checks under [Build the package](#build-the-package)** and the Windows App Certification Kit, on the package that is sent.

### Only in the account

- [ ] **State of the submission of `1.0-b7.1`:** in certification, published or refused. If it was refused, start with the reason.
- [ ] **Name.** An identity exists, so "Gunwale" should be reserved already: confirm it under *Manage app names*. A [reserved name](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/reserve-your-apps-name) that isn't used is let go after three months.
- [ ] **Price and markets:** free. Pick the markets.
- [ ] **Category.** There is [none for browsers](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/categories-and-subcategories). *Utilities + tools* fits best, with *Productivity* as the second one.
- [ ] **Age rating.** The IARC [questionnaire](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/age-ratings) is required and only shows in the account. Say that it is a browser and opens any website.
- [ ] **Privacy.** Answer *Yes* to whether the app accesses personal information (a browser handles history, passwords and addresses), and give the [policy](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/support-info). It is required then.
- [ ] **Listings.** At least [one language](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/add-and-edit-store-listing-info), with a description and a screenshot. Suggested: `en-US` and `pt-BR` now; `fr-FR` and `ru-RU`, which the package has too, once somebody who speaks them has read the texts.
- [ ] **Restricted capability:** paste the answer for `runFullTrust` under *Submission options*.
- [ ] **Notes for certification** (optional): it is a browser on the WebView2 of the system, it needs no account, and updates come through the Store.
- [ ] **Submit.**

| Text | Limit |
| --- | --- |
| Description | 10,000 characters |
| Short description | 1,000, better under 270 |
| What's new | 1,500; empty the first time |
| Product features | 20, of 200 characters each |
| Keywords | 7, of 40 characters each and 21 different words in all (Microsoft says so on the page for [MSI and EXE apps](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msi/add-additional-information)) |

### Not needed for a free app

- **Tax forms and payout account.** Microsoft [asks for them](https://learn.microsoft.com/en-us/partner-center/account-settings/set-up-your-payout-account) only from those who sell; the page is about its Marketplace, so go by what the account shows. They become necessary with a price or purchases inside the app.
- **A certificate of our own.** The Store signs the package.
- Trailers, Xbox pictures, a trial and sale prices.

### A rule for browsers

Policy [10.2.1](https://learn.microsoft.com/en-us/windows/apps/publish/store-policies) wants browsers to use the engine of Chromium or Gecko, at most two major versions old. Gunwale uses WebView2, which is Chromium and which Microsoft updates by itself. Say so in the notes for certification.
