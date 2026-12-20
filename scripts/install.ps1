<#
.SYNOPSIS
    Install a prebuilt nikyu binary on Windows and verify its SHA-256 checksum.

.DESCRIPTION
    Downloads the matching Windows release zip and SHA256SUMS from GitHub Releases,
    verifies the archive hash, installs nikyu.exe into %LOCALAPPDATA%\nikyu\bin
    (or -InstallDir / $env:NIKYU_INSTALL_DIR), and adds the directory to the user PATH.

.EXAMPLE
    irm https://raw.githubusercontent.com/Foreseas/Nikyu/main/scripts/install.ps1 | iex

.EXAMPLE
    .\scripts\install.ps1 -Version 0.1.1 -InstallDir "$env:LOCALAPPDATA\nikyu\bin"
#>
[CmdletBinding()]
param(
    [string]$Version = $env:NIKYU_VERSION,
    [string]$InstallDir = $env:NIKYU_INSTALL_DIR,
    [string]$Target = $env:NIKYU_TARGET,
    [string]$BaseUrl = $env:NIKYU_RELEASE_BASE_URL,
    [switch]$NoPathUpdate
)

$ErrorActionPreference = 'Stop'
$Repo = 'Foreseas/Nikyu'

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    $InstallDir = Join-Path $env:LOCALAPPDATA 'nikyu\bin'
}

if ([string]::IsNullOrWhiteSpace($Target)) {
    if (-not [Environment]::Is64BitOperatingSystem) {
        throw "Unsupported Windows architecture. Build from source with: cargo install --git https://github.com/$Repo --locked nikyu"
    }
    $Target = 'x86_64-pc-windows-msvc'
}

if ([string]::IsNullOrWhiteSpace($Version)) {
    if (-not [string]::IsNullOrWhiteSpace($BaseUrl)) {
        throw 'Version (-Version or $env:NIKYU_VERSION) is required when BaseUrl is set.'
    }
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest"
    $Version = $release.tag_name
}
$Version = $Version.TrimStart('v')
if ([string]::IsNullOrWhiteSpace($Version)) {
    throw 'Could not determine release version.'
}

if ([string]::IsNullOrWhiteSpace($BaseUrl)) {
    $BaseUrl = "https://github.com/$Repo/releases/download/v$Version"
}
$BaseUrl = $BaseUrl.TrimEnd('/')

$Name = "nikyu-$Version-$Target"
$Archive = "$Name.zip"
$TmpDir = Join-Path $env:TEMP ("nikyu-install-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null

try {
    $ZipPath = Join-Path $TmpDir $Archive
    $SumsPath = Join-Path $TmpDir 'SHA256SUMS'

    Write-Host "Downloading $Archive ..."
    Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile $ZipPath
    Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS" -OutFile $SumsPath

    $match = Get-Content -Path $SumsPath | ForEach-Object {
        $parts = ($_ -split '\s+', 2)
        if ($parts.Length -eq 2 -and ($parts[1].TrimStart('*') -eq $Archive)) {
            $parts[0].ToLowerInvariant()
        }
    } | Select-Object -First 1

    if ([string]::IsNullOrWhiteSpace($match)) {
        throw "No SHA-256 entry for $Archive in SHA256SUMS."
    }

    $actual = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $match) {
        throw "SHA-256 mismatch for $Archive: expected $match, got $actual."
    }
    Write-Host "Verified SHA-256 ($actual)"

    Expand-Archive -Path $ZipPath -DestinationPath $TmpDir -Force
    $BinSrc = Join-Path (Join-Path $TmpDir $Name) 'nikyu.exe'
    if (-not (Test-Path -Path $BinSrc -PathType Leaf)) {
        throw "Archive did not contain expected binary: $Name\nikyu.exe"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $BinDst = Join-Path $InstallDir 'nikyu.exe'
    Copy-Item -Path $BinSrc -Destination $BinDst -Force

    if (-not $NoPathUpdate) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $entries = @()
        if (-not [string]::IsNullOrWhiteSpace($userPath)) {
            $entries = $userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        }
        $alreadyPresent = $entries | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') }
        if (-not $alreadyPresent) {
            $newPath = (@($InstallDir) + $entries) -join ';'
            [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            Write-Host "Added $InstallDir to your user PATH (open a new terminal to use plain 'nikyu')."
        }
    }

    $verOut = & $BinDst --version
    Write-Host "Installed $verOut at $BinDst"
} finally {
    Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
}
