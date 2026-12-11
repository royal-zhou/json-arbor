# Run from PowerShell on a Windows x64 host with Rust, the Windows SDK, and NSIS.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

Push-Location (Join-Path $PSScriptRoot '..')
try {
    $root = (Get-Location).Path
    $target = 'x86_64-pc-windows-msvc'
    $metadata = cargo +stable metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'json-arbor').version
    $dist = Join-Path $root 'target\dist'
    New-Item -ItemType Directory -Force $dist | Out-Null

    $sdk = (Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots').KitsRoot10
    $rc = Get-ChildItem (Join-Path $sdk 'bin\*\x64\rc.exe') |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
        Select-Object -First 1
    if (!$rc) { throw 'Windows SDK resource compiler (rc.exe) is required.' }

    $resource = Join-Path $metadata.target_directory 'json-arbor-windows.res'
    New-Item -ItemType Directory -Force $metadata.target_directory | Out-Null
    & $rc.FullName /nologo /fo $resource 'scripts\windows_app.rc'

    $priorRustFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
    try {
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$priorRustFlags -C target-feature=+crt-static".Trim()
        cargo +stable rustc --locked --release --target $target -- -C "link-arg=$resource"
    } finally {
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $priorRustFlags
    }

    $makensis = (Get-Command makensis.exe -ErrorAction SilentlyContinue).Source
    if (!$makensis) {
        $makensis = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
        if (!(Test-Path $makensis)) { throw 'NSIS (makensis.exe) is required.' }
    }
    $app = Join-Path $metadata.target_directory "$target\release\json-arbor.exe"
    $icon = Join-Path $root 'assets\AppIcon.ico'
    $setup = Join-Path $dist "JSON-Arbor-$version-windows-x64-setup.exe"
    & $makensis /V3 "/DAPP_VERSION=$version" "/DAPP_EXE=$app" "/DAPP_ICON=$icon" "/DSETUP_EXE=$setup" 'scripts\windows_installer.nsi'
} finally {
    Pop-Location
}
