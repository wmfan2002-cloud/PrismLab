#Requires -Version 7.0
[CmdletBinding()]
param([switch]$Smoke)

$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
Push-Location -LiteralPath $root
try {
    & cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
    if ($LASTEXITCODE -ne 0) { throw 'Desktop formatting failed.' }
    & cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked --offline -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Desktop Clippy failed.' }
    & cargo test --manifest-path src-tauri/Cargo.toml --locked --offline
    if ($LASTEXITCODE -ne 0) { throw 'Desktop lifecycle tests failed.' }
    # Quoted so Node's test runner expands the pattern the same way as `npm test` on every platform.
    & node --test 'scripts/*.test.mjs'
    if ($LASTEXITCODE -ne 0) { throw 'Desktop Node tests (preparation, bootstrap page) failed.' }
    & cargo build --manifest-path src-tauri/Cargo.toml --locked --offline
    if ($LASTEXITCODE -ne 0) { throw 'Desktop build failed.' }
    if ($Smoke) {
        $suffix = if ($IsWindows) { '.exe' } else { '' }
        & "./src-tauri/target/debug/prismlab-desktop$suffix" --smoke
        if ($LASTEXITCODE -ne 0) { throw 'Desktop WebView smoke failed.' }
    }
}
finally { Pop-Location }
