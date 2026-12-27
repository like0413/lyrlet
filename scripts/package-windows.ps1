$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    Write-Host '[1/2] Checking the Rust toolchain and cargo-packager...'
    $hostTriple = (rustc -vV | Select-String '^host: ').Line
    if ($hostTriple -ne 'host: x86_64-pc-windows-msvc') {
        throw 'Use the x86_64-pc-windows-msvc Rust toolchain.'
    }
    $packager = '.\target\tools\bin\cargo-packager.exe'
    if (!(Test-Path $packager) -or (& $packager --version) -notmatch '0\.11\.8$') {
        cargo install cargo-packager --locked --version 0.11.8 --root target/tools --target-dir target/packager-build
        if ($LASTEXITCODE) { throw 'cargo-packager installation failed' }
    }
    Write-Host '[2/2] Building Release and creating the EXE installer...'
    & $packager --release -p lyrlet --verbose
    if ($LASTEXITCODE) { throw "Windows packaging failed (exit code $LASTEXITCODE)" }
} finally {
    Pop-Location
}
