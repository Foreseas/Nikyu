<#
.SYNOPSIS
Runs the validated Windows gnullvm checks from VALIDATION.md with LLVM-MinGW on PATH.

.DESCRIPTION
Finds LLVM-MinGW (by default ..\.nikyu-build-tools\llvm-mingw-*\bin next to this
repository), puts it first on PATH for this process only, selects the pinned
gnullvm toolchain from rust-toolchain.toml and runs the requested tasks with an
explicit --target, so the static-runtime flags do not affect host proc macros.
Adds %USERPROFILE%\.cargo\bin to PATH when cargo is not found. After a build it
prints the path of the runnable binary, target\x86_64-pc-windows-gnullvm\release\nikyu.exe.
Nothing outside this PowerShell process is modified.

.PARAMETER Task
One or more of fmt, clippy, test, build, bench, smoke, all (default: all).
"all" runs fmt, clippy, test, build and bench. "smoke" rebuilds the release binary and needs Python with pytest.

.PARAMETER LlvmMingw
Optional LLVM-MinGW directory (or its bin directory). Overrides NIKYU_LLVM_MINGW
and the default search.

.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File tools\windows-gnullvm.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File tools\windows-gnullvm.ps1 -Task fmt,test
#>
[CmdletBinding()]
param(
    # Comma-separated values also work with powershell -File (e.g. -Task fmt,test).
    [string[]]$Task = @('all'),
    [string]$LlvmMingw = $env:NIKYU_LLVM_MINGW
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-gnullvm'
$clangName = 'x86_64-w64-mingw32-clang.exe'

function Resolve-LlvmMingwBin {
    param([string]$Hint)
    $candidates = @()
    if ($Hint) {
        $candidates += (Join-Path $Hint 'bin')
        $candidates += $Hint
    } else {
        $tools = Join-Path (Split-Path -Parent $repo) '.nikyu-build-tools'
        if (Test-Path -LiteralPath $tools -PathType Container) {
            # Newest release first; directory names carry the release date.
            # Only x86_64-hosted releases: other hosts (aarch64, armv7, i686) share the
            # date prefix but their tools cannot build for this target here.
            $candidates += Get-ChildItem -LiteralPath $tools -Directory -Filter 'llvm-mingw-*' |
                Where-Object { $_.Name -like '*-x86_64' } |
                Sort-Object Name -Descending |
                ForEach-Object { Join-Path $_.FullName 'bin' }
        }
    }
    foreach ($bin in $candidates) {
        if (Test-Path -LiteralPath (Join-Path $bin $clangName) -PathType Leaf) {
            return (Resolve-Path -LiteralPath $bin).Path
        }
    }
    if ($Hint) {
        throw "LLVM-MinGW not found at '$Hint' (expected bin\$clangName)."
    }
    throw "LLVM-MinGW not found. Expected ..\.nikyu-build-tools\llvm-mingw-*\bin\$clangName next to $repo, or pass -LlvmMingw / set NIKYU_LLVM_MINGW."
}

# LASTEXITCODE is reset to $null before each native call; if the call could not
# start, it stays $null and counts as a failure instead of reusing an old 0.
function Get-ExitCode {
    if ($null -eq $global:LASTEXITCODE) { return 1 }
    return $global:LASTEXITCODE
}

$toolchainFile = Join-Path $repo 'rust-toolchain.toml'
$channelMatch = Select-String -LiteralPath $toolchainFile -Pattern '^\s*channel\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $channelMatch) {
    throw "Cannot read the pinned channel from $toolchainFile."
}
$toolchain = '+' + $channelMatch.Matches[0].Groups[1].Value + '-' + $target

$bin = Resolve-LlvmMingwBin $LlvmMingw
$env:Path = $bin + [IO.Path]::PathSeparator + $env:Path
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = Join-Path $bin $clangName
# rustup installs cargo in %USERPROFILE%\.cargo\bin, which is not always on PATH.
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (Test-Path -LiteralPath (Join-Path $cargoBin 'cargo.exe') -PathType Leaf) {
        $env:Path = $cargoBin + [IO.Path]::PathSeparator + $env:Path
    } else {
        throw 'cargo not found on PATH or in %USERPROFILE%\.cargo\bin.'
    }
}

$plans = [ordered]@{
    fmt    = @('fmt', '--all', '--', '--check')
    clippy = @('clippy', '--target', $target, '--workspace', '--all-targets', '--all-features', '--locked', '--', '-D', 'warnings')
    test   = @('test', '--target', $target, '--workspace', '--all-features', '--locked')
    build  = @('build', '--target', $target, '--release', '--locked', '--bin', 'nikyu')
    bench  = @('run', '--target', $target, '--release', '--locked', '-p', 'nikyu-core', '--example', 'benchmark')
}
$order = @('fmt', 'clippy', 'test', 'build', 'bench', 'smoke')
$Task = @($Task | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim().ToLowerInvariant() } | Where-Object { $_ })
foreach ($name in $Task) {
    if (($order + 'all') -notcontains $name) {
        throw "Unknown task '$name'. Use: $(($order + 'all') -join ', ')."
    }
}
if ($Task -contains 'all') {
    $selected = @('fmt', 'clippy', 'test', 'build', 'bench') + @($Task | Where-Object { $_ -eq 'smoke' })
} else {
    $selected = @($order | Where-Object { $Task -contains $_ })
}

Write-Host "Nikyu gnullvm checks: $($selected -join ', ')"
Write-Host "Toolchain: $toolchain | LLVM-MinGW: $bin"

$binaryPath = Join-Path $repo "target\$target\release\nikyu.exe"
$results = @()
Push-Location -LiteralPath $repo
# Native tools write progress to stderr; that must not become a terminating error.
$ErrorActionPreference = 'Continue'
try {
    foreach ($name in $selected) {
        Write-Host ""
        Write-Host "==> $name"
        $watch = [Diagnostics.Stopwatch]::StartNew()
        if ($name -eq 'smoke') {
            # Rebuild first (a no-op when fresh) so the smoke check never uses a stale binary.
            $buildArgs = $plans['build']
            $global:LASTEXITCODE = $null
            & cargo $toolchain @buildArgs
            $code = Get-ExitCode
            if ($code -eq 0) {
                if (Get-Command python -ErrorAction SilentlyContinue) {
                    $global:LASTEXITCODE = $null
                    & python (Join-Path $repo 'tools\smoke.py') --binary $binaryPath
                    $code = Get-ExitCode
                } else {
                    Write-Host 'python not found on PATH; the smoke check needs Python with pytest.'
                    $code = 127
                }
            }
        } else {
            $cargoArgs = $plans[$name]
            Write-Host "cargo $toolchain $($cargoArgs -join ' ')"
            $global:LASTEXITCODE = $null
            & cargo $toolchain @cargoArgs
            $code = Get-ExitCode
        }
        $watch.Stop()
        $results += [pscustomobject]@{ Task = $name; Result = $(if ($code -eq 0) { 'ok' } else { "FAILED ($code)" }); Seconds = [math]::Round($watch.Elapsed.TotalSeconds, 1) }
        if ($code -ne 0) {
            break
        }
    }
} finally {
    Pop-Location
}

Write-Host ""
$results | Format-Table -AutoSize | Out-String | Write-Host
$failed = @($results | Where-Object { $_.Result -ne 'ok' })
if (@($results | Where-Object { ($_.Task -eq 'build' -or $_.Task -eq 'smoke') -and $_.Result -eq 'ok' }).Count -gt 0) {
    # Only this gnullvm build is self-contained; a plain gnu target\debug\nikyu.exe
    # needs MinGW runtime DLLs and fails with STATUS_DLL_NOT_FOUND.
    Write-Host "Binary: $binaryPath"
}
if ($failed.Count -gt 0) {
    exit 1
}
exit 0
