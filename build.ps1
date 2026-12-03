# Builds the release exe with the GNU toolchain (no Visual Studio needed).
# Requires: rustup with the stable-x86_64-pc-windows-gnu toolchain, and MinGW-w64
# (winget install BrechtSanders.WinLibs.POSIX.UCRT).
$env:RUSTUP_TOOLCHAIN = "stable-x86_64-pc-windows-gnu"
$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" +
            [Environment]::GetEnvironmentVariable("Path", "User") + ";" + "$env:USERPROFILE\.cargo\bin"
# Rust embeds source paths in the exe for panic messages. Replace the home folder so the
# builder's Windows user name does not end up inside a binary that gets shared.
$env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~"
Set-Location $PSScriptRoot
cargo build --release
if ($LASTEXITCODE -eq 0) { Write-Host "Built: $PSScriptRoot\target\release\better-bing-wallpaper.exe" }
# Releasing: attach the exe to the GitHub release under exactly this name, better-bing-wallpaper.exe.
# The app's updater only takes an asset with that name (and GitHub's SHA-256 digest for it).
