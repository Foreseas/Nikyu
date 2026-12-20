# Install

Nikyu is one binary named `nikyu`. Install it once, globally, and use it in any project; no clone is needed. Windows comes first, Linux and macOS follow. To use it from an MCP host, see [MCP.md](MCP.md#host-setup).

## Windows (PowerShell)

**Install script** (prebuilt binary, no Rust needed; verifies SHA-256 against `SHA256SUMS`, installs `nikyu.exe` into `%LOCALAPPDATA%\nikyu\bin` and adds it to your user PATH):

```powershell
irm https://raw.githubusercontent.com/Foreseas/Nikyu/main/scripts/install.ps1 | iex
```

To pin a version or custom folder, download [scripts/install.ps1](../scripts/install.ps1) and pass `-Version 0.1.1` or `-InstallDir C:\tools\nikyu` (or set `NIKYU_VERSION` / `NIKYU_INSTALL_DIR`).

**From source** with Cargo (see the [build requirements](#build-requirements-for-source-installs)):

```powershell
cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu
nikyu --version
```

Cargo installs `nikyu.exe` into `%USERPROFILE%\.cargo\bin`, which rustup already puts on PATH.

## Linux and macOS (sh)

**Install script** (prebuilt binary, no Rust needed; detects OS/architecture, verifies SHA-256 against `SHA256SUMS`, installs into `~/.local/bin`):

```sh
curl -fsSL https://raw.githubusercontent.com/Foreseas/Nikyu/main/scripts/install.sh | sh
```

Options: `--version 0.1.1`, `--dir /usr/local/bin`, `--target TRIPLE` (or `NIKYU_VERSION`, `NIKYU_INSTALL_DIR`, `NIKYU_TARGET`). Example:

```sh
curl -fsSL https://raw.githubusercontent.com/Foreseas/Nikyu/main/scripts/install.sh | sh -s -- --dir "$HOME/.local/bin"
```

**Manual download** (replace `T` with one of `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`):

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

**From source:** `cargo install --git https://github.com/Foreseas/Nikyu --locked nikyu` (installs into `~/.cargo/bin`).

Prebuilt archives are produced by `.github/workflows/release.yml` for Windows x64 (`x86_64-pc-windows-msvc`), Linux x64 (`x86_64-unknown-linux-gnu` and static `x86_64-unknown-linux-musl`), Linux arm64 (`aarch64-unknown-linux-gnu`), macOS arm64 (`aarch64-apple-darwin`) and macOS x64 (`x86_64-apple-darwin`). macOS may quarantine a downloaded binary; `xattr -d com.apple.quarantine ~/.local/bin/nikyu` clears it.

## Verify

```sh
nikyu --version
nikyu doctor
```

## Update

- Prebuilt binary: re-run the install script; it replaces the installed binary.
- Source install: `cargo install --git https://github.com/Foreseas/Nikyu --locked --force nikyu`

## Build requirements for source installs

- **Rust 1.98 or newer** (`rustup update stable`, then check `rustc --version`). `cargo install --git` builds with your active toolchain: the pin in `rust-toolchain.toml` only applies inside a clone of the repository.
- **Windows:** the default MSVC toolchain with the Visual Studio C++ Build Tools ("Desktop development with C++"), which is what the release binaries use. A GNU-host Rust toolchain also needs MinGW-w64 tools, including `dlltool`; without them the build stops with `error calling dlltool 'dlltool.exe': program not found`. In that case use the prebuilt binary or switch to the MSVC toolchain.
- **Linux and macOS:** a C compiler and linker (build-essential, or the Xcode command line tools).
