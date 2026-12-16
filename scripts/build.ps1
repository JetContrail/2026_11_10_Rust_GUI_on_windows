# Builds paint with the GNU toolchain (#38). Default: cargo build --release --locked
#   ./scripts/build.ps1                  # release build
#   ./scripts/build.ps1 test --workspace # any cargo arguments
#
# Dependencies such as windows-link use raw-dylib, so rustc creates Windows
# import libraries with dlltool while building. This needs GNU binutils:
# - rustc takes the first dlltool.exe on PATH. An LLVM dlltool (llvm-mingw)
#   produces libraries that GNU ld links incorrectly, and paint.exe crashes at
#   startup with 0xC0000005. This script passes rustup's GNU dlltool with
#   `-C dlltool`. The libraries are embedded in each dependency's rlib, and the
#   changed rustflags make Cargo rebuild crates built with another dlltool.
# - GNU dlltool runs the GNU assembler (as.exe), which rustup does not ship.
#   It must come from a GNU MinGW-w64 install (README: MinGW-Builds).
$ErrorActionPreference = "Stop"
$cargoArgs = if ($args.Count -gt 0) { $args } else { @("build", "--release", "--locked") }

$sysroot = (rustc --print sysroot).Trim()
$dlltool = Join-Path $sysroot "lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained\dlltool.exe"
if (-not (Test-Path -LiteralPath $dlltool)) {
    throw "$dlltool not found. Run: rustup default stable-x86_64-pc-windows-gnu"
}

$gnuAs = $null
foreach ($dir in $env:PATH -split ";") {
    if (-not $dir) { continue }
    $candidate = Join-Path $dir "as.exe" -ErrorAction SilentlyContinue
    if (-not $candidate -or -not (Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
    if ((& $candidate --version 2>$null | Out-String) -match "GNU") {
        $gnuAs = $candidate
        break
    }
}
if (-not $gnuAs) {
    throw @"
GNU assembler (as.exe) not found on PATH. Install GNU MinGW-w64 and add its bin folder to PATH:
  https://github.com/niXman/mingw-builds-binaries/releases (x86_64-*-release-posix-seh-msvcrt)
See README (Build).
"@
}
# Environment changes are restored afterwards so the calling shell is unchanged.
$savedPath = $env:PATH
$savedRustflags = $env:CARGO_ENCODED_RUSTFLAGS
# dlltool runs the first as.exe on PATH.
$env:PATH = "$(Split-Path -Parent $gnuAs);$env:PATH"

# CARGO_ENCODED_RUSTFLAGS replaces the rustflags in .cargo/config.toml; keep the
# first four flags in sync with it.
$rustflags = @(
    "-C", "target-feature=+crt-static",
    "-C", "link-self-contained=yes",
    "-C", "dlltool=$dlltool"
)
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $rustflags -join [char]0x1f
    cargo @cargoArgs
} finally {
    $env:PATH = $savedPath
    $env:CARGO_ENCODED_RUSTFLAGS = $savedRustflags
}
exit $LASTEXITCODE
