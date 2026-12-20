param(
    [switch]$Release,
    [switch]$Installer
)

$ErrorActionPreference = "Stop"

# Dynamically locate MSVC Build Tools using vswhere.exe when invoked from a plain shell.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$msvcRoot = $null
if (Test-Path $vswhere) {
    $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($vsPath) {
        $msvcRoot = Join-Path $vsPath "VC\Tools\MSVC"
    }
}
if (-not $msvcRoot -or -not (Test-Path $msvcRoot)) {
    $msvcRoot = "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC"
}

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

$cargoToml = Get-Content "Cargo.toml" -Raw
$appVer = if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') { $Matches[1] } else { "1.1.0" }

if ($Release) {
    Write-Host "Building release binary..."
    cargo build --release -p mdm-app
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $portableOut = "target\release\mdm-portable-v$appVer.exe"
    Copy-Item -Force "target\release\mdm.exe" $portableOut
    Write-Host "Copied portable binary to $portableOut"
}

if ($Installer) {
    $isccCmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    $isccCandidates = @(
        $(if ($isccCmd) { $isccCmd.Source }),
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe",
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")
    ) | Where-Object { $_ -and (Test-Path $_) }
    $iscc = $isccCandidates | Select-Object -First 1
    if ($iscc) {
        & $iscc "/DMyAppVersion=$appVer" "installer\mdm.iss"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } else {
        Write-Warning "Inno Setup 6 (ISCC.exe) not found. Skipping installer compilation."
    }
}
