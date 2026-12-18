param(
    [switch]$Release,
    [switch]$Installer
)

$ErrorActionPreference = "Stop"

# Ensure MSVC Build Tools and Windows SDK are configured when invoked from a plain shell.
$msvcRoot = "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC"
if (Test-Path $msvcRoot) {
    $ver = Get-ChildItem $msvcRoot | Sort-Object Name -Descending | Select-Object -First 1
    if ($ver) {
        $env:PATH = "$($ver.FullName)\bin\Hostx64\x64;$env:PATH"
        $sdkLibRoot = "C:\Program Files (x86)\Windows Kits\10\Lib"
        $sdkIncRoot = "C:\Program Files (x86)\Windows Kits\10\Include"
        $sdkLibVer = Get-ChildItem $sdkLibRoot -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
        $sdkIncVer = Get-ChildItem $sdkIncRoot -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
        if ($sdkLibVer -and $sdkIncVer) {
            $env:INCLUDE = "$($ver.FullName)\include;$($sdkIncVer.FullName)\ucrt;$($sdkIncVer.FullName)\um;$($sdkIncVer.FullName)\shared"
            $env:LIB = "$($ver.FullName)\lib\x64;$($sdkLibVer.FullName)\ucrt\x64;$($sdkLibVer.FullName)\um\x64"
        }
    }
}

Write-Host "Running workspace tests..."
cargo test --workspace
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if ($Release) {
    Write-Host "Building release binary..."
    cargo build --release -p mdm-app
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

if ($Installer) {
    $iscc = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
    if (Test-Path $iscc) {
        & $iscc "installer\mdm.iss"
    } else {
        Write-Warning "Inno Setup 6 (ISCC.exe) not found. Skipping installer compilation."
    }
}
