# CI: installs llvm-mingw (clang/lld/llvm-dlltool, see .cargo/config.toml) and
# puts it first on PATH for the following GitHub Actions steps. The runner's
# GNU MinGW installs are removed from PATH so the build proves it needs only
# rustup + llvm-mingw, like the README build instructions (#38).
param(
    [string]$Release = "20261215",
    [string]$Dir = "C:\llvm-mingw"
)
$ErrorActionPreference = "Stop"
$name = "llvm-mingw-$Release-ucrt-x86_64"
Invoke-WebRequest "https://github.com/mstorsjo/llvm-mingw/releases/download/$Release/$name.zip" -OutFile "$env:RUNNER_TEMP\llvm-mingw.zip"
Expand-Archive "$env:RUNNER_TEMP\llvm-mingw.zip" -DestinationPath $Dir
$bin = Join-Path $Dir "$name\bin"
$rest = $env:PATH -split ';' | Where-Object { $_ -and $_ -notmatch '^C:\\(mingw64|Strawberry)\\' }
"PATH=$bin;$($rest -join ';')" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
& "$bin\x86_64-w64-mingw32-clang.exe" --version
