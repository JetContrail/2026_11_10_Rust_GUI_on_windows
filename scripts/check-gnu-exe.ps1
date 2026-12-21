# Verifies paint.exe was built for x86_64-pc-windows-gnu and runs standalone:
# it must contain the MinGW-w64 runtime, must be linked by LLVM lld (GNU ld
# mislinks the LLVM import libraries, #38), and must not depend on the MSVC
# runtime or on MinGW runtime DLLs.
param(
    [string]$Exe = "target/release/paint.exe"
)
$ErrorActionPreference = "Stop"
# .NET resolves relative paths against the process directory, not $PWD.
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$bytes = [System.IO.File]::ReadAllBytes($Exe)
$text = [System.Text.Encoding]::ASCII.GetString($bytes)

# PE optional header MajorLinkerVersion: GNU ld writes 2 (binutils 2.x).
$linkerMajor = $bytes[[BitConverter]::ToInt32($bytes, 0x3C) + 24 + 2]
if ($linkerMajor -eq 2) {
    throw "$Exe is linked with GNU ld; expected llvm-mingw's lld (.cargo/config.toml, #38)"
}

if (-not $text.Contains("Mingw-w64 runtime failure")) {
    throw "$Exe is not linked with the GNU (MinGW-w64) toolchain"
}
$forbidden = @("vcruntime", "msvcp", "api-ms-win-crt-", "libgcc_s_", "libwinpthread", "libstdc++")
foreach ($dll in $forbidden) {
    if ($text.IndexOf($dll, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw "$Exe depends on a non-system runtime DLL ($dll*)"
    }
}
Write-Host "OK: $Exe has the MinGW-w64 runtime, linker version $linkerMajor (lld), and needs no MSVC / MinGW runtime DLLs"
