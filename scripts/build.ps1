# Builds with the GNU dlltool bundled with rustup (stable-x86_64-pc-windows-gnu),
# even when another MinGW such as llvm-mingw is first on PATH.
#
# rustc creates import libraries with the first dlltool.exe on PATH. An LLVM
# dlltool (llvm-mingw) produces libraries that GNU ld links incorrectly, and the
# resulting paint.exe crashes at startup with 0xC0000005 (#38). The libraries
# are embedded in each dependency's rlib, so this script passes `-C dlltool`
# through rustflags: the changed flags also make Cargo rebuild every crate
# instead of reusing rlibs built with the wrong dlltool.
#
# Usage: ./scripts/build.ps1                  # cargo build --release --locked
#        ./scripts/build.ps1 test --workspace # any cargo arguments
$ErrorActionPreference = "Stop"
$cargoArgs = if ($args.Count -gt 0) { $args } else { @("build", "--release", "--locked") }

$sysroot = (rustc --print sysroot).Trim()
$dlltool = Join-Path $sysroot "lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained\dlltool.exe"
if (-not (Test-Path -LiteralPath $dlltool)) {
    throw "$dlltool not found. Run: rustup default stable-x86_64-pc-windows-gnu"
}
# CARGO_ENCODED_RUSTFLAGS replaces the rustflags in .cargo/config.toml; keep the
# first four flags in sync with it.
$rustflags = @(
    "-C", "target-feature=+crt-static",
    "-C", "link-self-contained=yes",
    "-C", "dlltool=$dlltool"
)
$env:CARGO_ENCODED_RUSTFLAGS = $rustflags -join [char]0x1f
cargo @cargoArgs
exit $LASTEXITCODE
