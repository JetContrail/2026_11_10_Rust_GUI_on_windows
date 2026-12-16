# Builds paint with the GNU toolchain (#38). Default: cargo build --release --locked
#   ./scripts/build.ps1                  # release build
#   ./scripts/build.ps1 test --workspace # any cargo arguments
#
# Dependencies such as windows-link use raw-dylib, so rustc creates Windows
# import libraries with dlltool while building. This needs GNU binutils:
# - rustc takes the first dlltool.exe on PATH. An LLVM dlltool (llvm-mingw)
#   produces libraries that GNU ld links incorrectly, and paint.exe crashes at
#   startup with 0xC0000005.
# - GNU dlltool runs the as.exe in its own directory. rustup ships dlltool but
#   no as.exe, so a GNU MinGW-w64 install (README: MinGW-Builds) is required.
# This script passes the GNU dlltool of that install with `-C dlltool`. The
# import libraries are embedded in each dependency's rlib, and the changed
# rustflags make Cargo rebuild crates built with another dlltool.
$ErrorActionPreference = "Stop"
$cargoArgs = if ($args.Count -gt 0) { $args } else { @("build", "--release", "--locked") }

$dlltool = $null
foreach ($dir in $env:PATH -split ";") {
    if (-not $dir) { continue }
    $candidate = Join-Path $dir "dlltool.exe" -ErrorAction SilentlyContinue
    if (-not $candidate -or -not (Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
    if (-not (Test-Path -LiteralPath (Join-Path $dir "as.exe") -PathType Leaf)) { continue }
    if ((& $candidate --version 2>$null | Out-String) -match "GNU") {
        $dlltool = $candidate
        break
    }
}
if (-not $dlltool) {
    throw @"
GNU binutils (dlltool.exe + as.exe) not found on PATH. Install GNU MinGW-w64 and add its bin folder to PATH:
  https://github.com/niXman/mingw-builds-binaries/releases (x86_64-*-release-posix-seh-msvcrt)
See README (Build).
"@
}
Write-Host "dlltool: $dlltool"

# CARGO_ENCODED_RUSTFLAGS replaces the rustflags in .cargo/config.toml; keep the
# first four flags in sync with it. It is restored so the calling shell is unchanged.
$rustflags = @(
    "-C", "target-feature=+crt-static",
    "-C", "link-self-contained=yes",
    "-C", "dlltool=$dlltool"
)
$savedRustflags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $rustflags -join [char]0x1f
    cargo @cargoArgs
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $savedRustflags
}
exit $LASTEXITCODE
