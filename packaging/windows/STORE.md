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
