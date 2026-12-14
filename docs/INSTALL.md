# Install

Nikyu is one binary named `nikyu`. Install it once, globally, and use it in any project; no clone is needed. Windows comes first, Linux and macOS follow. To use it from an MCP host, see [MCP.md](MCP.md#host-setup).

## Windows (PowerShell)

**Prebuilt binary** (no Rust needed). The release is public, so no login or GitHub CLI is required. This downloads the archive, verifies its SHA-256 against `SHA256SUMS`, installs `nikyu.exe` into `%LOCALAPPDATA%\Programs\nikyu` and puts that folder on your user PATH:

```powershell
$v    = (Invoke-RestMethod https://api.github.com/repos/Foreseas/Nikyu/releases/latest).tag_name.TrimStart('v')
$name = "nikyu-$v-x86_64-pc-windows-msvc"
$base = "https://github.com/Foreseas/Nikyu/releases/download/v$v"
$tmp  = Join-Path $env:TEMP "nikyu-$v"
New-Item -ItemType Directory -Force $tmp | Out-Null
Invoke-WebRequest "$base/$name.zip" -OutFile "$tmp\$name.zip"
Invoke-WebRequest "$base/SHA256SUMS" -OutFile "$tmp\SHA256SUMS"
$want = ((Select-String -Path "$tmp\SHA256SUMS" -Pattern "$name.zip" -SimpleMatch).Line -split '\s+')[0]
$have = (Get-FileHash "$tmp\$name.zip" -Algorithm SHA256).Hash.ToLower()
if ($have -ne $want) { throw "SHA-256 mismatch: expected $want, got $have" }
Expand-Archive "$tmp\$name.zip" -DestinationPath $tmp -Force
$dir = Join-Path $env:LOCALAPPDATA 'Programs\nikyu'
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item "$tmp\$name\nikyu.exe" $dir -Force
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $dir) {
    [Environment]::SetEnvironmentVariable('Path', "$dir;$userPath", 'User')
}
& "$dir\nikyu.exe" --version                  # new terminals find plain nikyu
```

**From source** with Cargo (see the [build requirements](#build-requirements-for-source-installs)):

```powershell
cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu
nikyu --version
```

Cargo installs `nikyu.exe` into `%USERPROFILE%\.cargo\bin`, which rustup already puts on PATH.

## Linux and macOS (sh)

Prebuilt binary; pick `T` for your platform (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin` or `x86_64-apple-darwin`):

```sh
V=$(curl -fsSL https://api.github.com/repos/Foreseas/Nikyu/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p')
T=x86_64-unknown-linux-gnu
curl -fsSLO "https://github.com/Foreseas/Nikyu/releases/download/v$V/nikyu-$V-$T.tar.gz"
curl -fsSLO "https://github.com/Foreseas/Nikyu/releases/download/v$V/SHA256SUMS"
sha256sum --ignore-missing -c SHA256SUMS      # macOS: shasum -a 256 --ignore-missing -c SHA256SUMS
tar -xzf "nikyu-$V-$T.tar.gz"
mkdir -p ~/.local/bin && cp "nikyu-$V-$T/nikyu" ~/.local/bin/   # ~/.local/bin must be on PATH
nikyu --version
```

From source: `cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu` (installs into `~/.cargo/bin`).

The binaries are built by `.github/workflows/release.yml` when a `v*` tag is pushed. macOS may quarantine a downloaded binary; `xattr -d com.apple.quarantine ~/.local/bin/nikyu` clears it.

## Update

- Source install: `cargo install --git https://github.com/Foreseas/Nikyu --locked --force nikyu`
- Prebuilt binary: run the same download commands again; they replace the installed binary.

## Build requirements for source installs

- **Rust 1.98 or newer** (`rustup update stable`, then check `rustc --version`). `cargo install --git` builds with your active toolchain: the pin in `rust-toolchain.toml` only applies inside a clone of the repository.
- **Windows:** the default MSVC toolchain with the Visual Studio C++ Build Tools ("Desktop development with C++"), which is what the release binaries use. A GNU-host Rust toolchain also needs MinGW-w64 tools, including `dlltool`; without them the build stops with `error calling dlltool 'dlltool.exe': program not found`. In that case use the prebuilt binary or switch to the MSVC toolchain.
- **Linux and macOS:** a C compiler and linker (build-essential, or the Xcode command line tools).
