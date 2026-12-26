<#
.SYNOPSIS
    Builds the MSIX package of Gunwale for the Microsoft Store.

.DESCRIPTION
    Needs the Windows SDK (makeappx.exe and makepri.exe). The package is not signed: the Store signs
    it after the certification. To try it before that, turn on Developer Mode in Windows, run this
    script with -Unpacked and then the Add-AppxPackage command that it prints.

.PARAMETER Binary
    gunwale.exe compiled with "--features store". Without it, the script compiles one.

.PARAMETER OutDir
    Output directory (default: dist).

.PARAMETER Version
    Version of the browser (without leading "v"). Defaults to the Cargo.toml version.

.PARAMETER Arch
    Architecture of the binary: x64 (default) or arm64.

.PARAMETER SdkBin
    Folder with makeappx.exe and makepri.exe. Defaults to the newest Windows SDK installed.

.PARAMETER Unpacked
    Also leaves the files of the package in a folder that Windows can register for a test.
#>
[CmdletBinding()]
param(
    [string]$Binary = "",
    [string]$OutDir = "",
    [string]$Version = "",
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [string]$SdkBin = "",
    [switch]$Unpacked
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path

# The Store wants four numbers, the last one 0, and each package higher than the one before:
# 1.0.0-beta.7.1 -> 1.0.371.0, 1.0.0-beta.8 -> 1.0.380.0, 1.0.0-rc.1 -> 1.0.610.0, 1.0.0 -> 1.0.900.0,
# 1.0.1 -> 1.0.1900.0. (1.0.0-beta.7 itself was 1.0.307.0, before there was room for a fix of a beta.)
function ConvertTo-PackageVersion([string]$SemVer) {
    if ($SemVer -notmatch '^(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta|rc)\.(\d+)(?:\.(\d+))?)?$') {
        throw "No package version for '$SemVer'"
    }
    $major, $minor, $patch = [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
    $step = 900
    if ($Matches.ContainsKey(4)) {
        $number = [int]$Matches[5]
        $fix = if ($Matches.ContainsKey(6)) { [int]$Matches[6] } else { 0 }
        if ($number -gt 29 -or $fix -gt 9) {
            throw "Pre-release number too high in '$SemVer'"
        }
        $step = @{ alpha = 0; beta = 300; rc = 600 }[$Matches[4]] + $number * 10 + $fix
    }
    $build = $patch * 1000 + $step
    if ($major -lt 1 -or $major -gt 65535 -or $minor -gt 65535 -or $build -gt 65535) {
        throw "'$SemVer' does not fit in a package version"
    }
    return "$major.$minor.$build.0"
}

function Find-SdkBin {
    $hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }
    $kits = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
    $found = Get-ChildItem -Path $kits -Directory -Filter "10.*" -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName $hostArch } |
        Where-Object { (Test-Path (Join-Path $_ "makeappx.exe")) -and (Test-Path (Join-Path $_ "makepri.exe")) } |
        Select-Object -First 1
    if (-not $found) {
        throw "makeappx.exe and makepri.exe not found in $kits. Install the Windows SDK or use -SdkBin."
    }
    return $found
}

function Invoke-Tool([string]$Tool, [string[]]$Arguments) {
    & $Tool @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "$(Split-Path -Leaf $Tool) failed with exit code $LASTEXITCODE"
    }
}

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Join-Path $RepoRoot "Cargo.toml"
    $match = Select-String -Path $cargoToml -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $match) {
        throw "Could not determine package version from $cargoToml"
    }
    $Version = $match.Matches[0].Groups[1].Value
}
$Version = $Version.TrimStart("v")
$packageVersion = ConvertTo-PackageVersion $Version

if ([string]::IsNullOrWhiteSpace($SdkBin)) {
    $SdkBin = Find-SdkBin
}
$makeappx = Join-Path $SdkBin "makeappx.exe"
$makepri = Join-Path $SdkBin "makepri.exe"

if ([string]::IsNullOrWhiteSpace($Binary)) {
    $target = @{ x64 = "x86_64-pc-windows-msvc"; arm64 = "aarch64-pc-windows-msvc" }[$Arch]
    Invoke-Tool "cargo" @(
        "build", "--release", "--features", "store", "--target", $target,
        "--manifest-path", (Join-Path $RepoRoot "Cargo.toml"), "--target-dir", (Join-Path $RepoRoot "target")
    )
    $Binary = Join-Path $RepoRoot "target/$target/release/gunwale.exe"
}
if (-not (Test-Path -LiteralPath $Binary -PathType Leaf)) {
    throw "Release binary not found: $Binary"
}

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $RepoRoot "dist"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

$bundleName = "gunwale-v$Version-windows-$Arch-store"
$msix = Join-Path $OutDir "$bundleName.msix"
$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("gunwale-msix-" + [System.Guid]::NewGuid().ToString("N"))
$stageDir = Join-Path $tempRoot $bundleName

try {
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "Assets") -Destination $stageDir -Recurse

    $manifest = New-Object System.Xml.XmlDocument
    $manifest.PreserveWhitespace = $true
    $manifest.Load((Join-Path $PSScriptRoot "AppxManifest.xml"))
    $manifest.Package.Identity.SetAttribute("Version", $packageVersion)
    $manifest.Package.Identity.SetAttribute("ProcessorArchitecture", $Arch)
    $stagedManifest = Join-Path $stageDir "AppxManifest.xml"
    $manifest.Save($stagedManifest)

    # resources.pri tells Windows which size of each icon to use.
    $priConfig = Join-Path $tempRoot "priconfig.xml"
    Invoke-Tool $makepri @("createconfig", "/cf", $priConfig, "/dq", "en-US", "/o")
    # One file for everything: resource packages only exist inside a bundle.
    $config = New-Object System.Xml.XmlDocument
    $config.Load($priConfig)
    foreach ($node in @($config.SelectNodes("/resources/packaging"))) {
        $node.ParentNode.RemoveChild($node) | Out-Null
    }
    $config.Save($priConfig)
    Invoke-Tool $makepri @(
        "new", "/pr", $stageDir, "/cf", $priConfig, "/mn", $stagedManifest,
        "/of", (Join-Path $stageDir "resources.pri"), "/o"
    )

    Copy-Item -LiteralPath $Binary -Destination (Join-Path $stageDir "gunwale.exe")
    foreach ($file in "LICENSE", "THIRD-PARTY-NOTICES.md") {
        Copy-Item -LiteralPath (Join-Path $RepoRoot $file) -Destination $stageDir
    }

    Invoke-Tool $makeappx @("pack", "/d", $stageDir, "/p", $msix, "/h", "SHA256", "/o")

    $hash = (Get-FileHash -LiteralPath $msix -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "Created Store package: $msix ($((Get-Item -LiteralPath $msix).Length) bytes)"
    Write-Host "Package version: $packageVersion"
    Write-Host "SHA256: $hash"

    if ($Unpacked) {
        $folder = Join-Path $OutDir $bundleName
        if (Test-Path -LiteralPath $folder) {
            Remove-Item -LiteralPath $folder -Recurse -Force
        }
        Copy-Item -LiteralPath $stageDir -Destination $folder -Recurse
        Write-Host "To try it (Developer Mode on):"
        Write-Host "  Add-AppxPackage -Register `"$(Join-Path $folder 'AppxManifest.xml')`""
    }
}
finally {
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
