# Build the OrbiCrew workbench frontend on Windows (pure Rust -> WebAssembly, no npm).
# Usage (PowerShell):  cd <repo>;  .\scripts\build_frontend.ps1
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)
$env:Path = "$HOME\.cargo\bin;$env:Path"

if (-not (rustup target list --installed | Select-String -Pattern '^wasm32-unknown-unknown$')) {
    Write-Host "[orbicrew] installing wasm32-unknown-unknown target..."
    rustup target add wasm32-unknown-unknown
}

$wbVersion = (Select-String -Path Cargo.lock -Pattern '^name = "wasm-bindgen"$' -Context 0,2 |
    Select-Object -First 1).Context.PostContext | Select-String '^version' | ForEach-Object { ($_ -split '"')[1] }

if (-not (Get-Command wasm-bindgen -ErrorAction SilentlyContinue)) {
    Write-Host "[orbicrew] wasm-bindgen CLI not found; installing wasm-bindgen-cli $wbVersion..."
    cargo install wasm-bindgen-cli --version $wbVersion --locked
}

Write-Host "[orbicrew] building frontend (release, wasm32-unknown-unknown)..."
cargo build -p orbicrew-frontend --release --target wasm32-unknown-unknown

Write-Host "[orbicrew] running wasm-bindgen..."
New-Item -ItemType Directory -Force -Path frontend\dist | Out-Null
wasm-bindgen --target web --out-dir frontend/dist --out-name orbicrew_frontend `
    target/wasm32-unknown-unknown/release/orbicrew_frontend.wasm

Copy-Item frontend\static\index.html frontend\dist\index.html -Force
Copy-Item frontend\static\style.css frontend\dist\style.css -Force

Write-Host "[orbicrew] frontend bundle ready in frontend/dist"
Get-ChildItem frontend\dist
