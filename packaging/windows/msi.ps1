# Build mailo's MSI (x64, unsigned) with cargo-wix and WiX Toolset v3. Windows only.
#
#   ./packaging/windows/msi.ps1 [-Output target/wix/mailo-x86_64.msi]
#
# cargo-wix is installed when it is not there; WiX is taken from $env:WIX, or installed with
# Chocolatey. The third-party notices want python and cargo-about (scripts/third-party-notices.py). Signing would be `signtool` on the MSI, with a code-signing certificate.
param([string]$Output = "target/wix/mailo-x86_64.msi")

$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Join-Path $PSScriptRoot "../..")

# The C runtime is linked in: a clean Windows does not have the Visual C++ one.
$env:RUSTFLAGS = "-C target-feature=+crt-static"
# `desktop` is our desktop's extras: not in a Windows build. `mailow.exe` is what the Start menu
# runs (crates/mail-app/src/bin/mailow.rs).
cargo build --release --locked --no-default-features --features windows-launcher `
    -p mail-app --bin mailo --bin mailow

# Where main.wxs looks for the icon.
New-Item -ItemType Directory -Force target/wix | Out-Null
Copy-Item packaging/windows/mailo.ico target/wix/mailo.ico
# And for the licences: mailo's own and those of what is compiled into it, for the features
# built above.
Copy-Item LICENSE-MIT, LICENSE-APACHE target/wix/
python scripts/third-party-notices.py target/wix/THIRD-PARTY-NOTICES.txt `
    --no-default-features --features windows-launcher

cargo install --locked cargo-wix@0.3.9
if ($env:WIX) {
    $wix = $env:WIX
} else {
    choco install wixtoolset --version 3.14.1 -y --no-progress
    $wix = Join-Path ${env:ProgramFiles(x86)} 'WiX Toolset v3.14'
}
cargo wix --package mail-app --no-build --nocapture `
    --bin-path (Join-Path $wix 'bin') `
    --include packaging/windows/main.wxs `
    --output $Output
