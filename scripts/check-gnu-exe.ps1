# Verifies paint.exe was linked by the GNU toolchain (x86_64-pc-windows-gnu)
# and runs standalone: it must contain the MinGW-w64 runtime and must not
# depend on the MSVC runtime or on MinGW runtime DLLs.
param(
    [string]$Exe = "target/release/paint.exe"
)
$ErrorActionPreference = "Stop"
# .NET resolves relative paths against the process directory, not $PWD.
$Exe = (Resolve-Path -LiteralPath $Exe).Path

$text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($Exe))

if (-not $text.Contains("Mingw-w64 runtime failure")) {
    throw "$Exe is not linked with the GNU (MinGW-w64) toolchain"
}
$forbidden = @("vcruntime", "msvcp", "api-ms-win-crt-", "libgcc_s_", "libwinpthread", "libstdc++")
foreach ($dll in $forbidden) {
    if ($text.IndexOf($dll, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw "$Exe depends on a non-system runtime DLL ($dll*)"
    }
}
Write-Host "OK: $Exe is GNU-linked and needs no MSVC / MinGW runtime DLLs"
