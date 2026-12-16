# Builds with the GNU tools bundled with rustup (stable-x86_64-pc-windows-gnu),
# even when another MinGW such as llvm-mingw is first on PATH.
#
# rustc creates import libraries with the first dlltool.exe on PATH. An LLVM
# dlltool (llvm-mingw) produces libraries that GNU ld links incorrectly, and the
# resulting paint.exe crashes at startup with 0xC0000005 (#38). Putting rustup's
# self-contained tool directory first makes rustc use its GNU dlltool.
#
# Usage: ./scripts/build.ps1                  # cargo build --release --locked
#        ./scripts/build.ps1 test --workspace # any cargo arguments
$ErrorActionPreference = "Stop"
$cargoArgs = if ($args.Count -gt 0) { $args } else { @("build", "--release", "--locked") }

$sysroot = (rustc --print sysroot).Trim()
$tools = Join-Path $sysroot "lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained"
if (-not (Test-Path -LiteralPath (Join-Path $tools "dlltool.exe"))) {
    throw "dlltool.exe not found in $tools. Run: rustup default stable-x86_64-pc-windows-gnu"
}
$env:PATH = "$tools;$env:PATH"
cargo @cargoArgs
exit $LASTEXITCODE
