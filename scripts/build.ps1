param(
    [switch]$Release,
    [switch]$Installer,
    [ValidateSet("x64", "arm64", "both")]
    [string]$Arch = "x64",
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"

$origPath = $env:PATH
$origInclude = $env:INCLUDE
$origLib = $env:LIB

$hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }

function Find-MsvcRoot {
    param([string]$TargetArch)
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $component = if ($TargetArch -eq "arm64") {
        "Microsoft.VisualStudio.Component.VC.Tools.ARM64"
    } else {
        "Microsoft.VisualStudio.Component.VC.Tools.x86.x64"
    }
    if (Test-Path $vswhere) {
        $vsPath = & $vswhere -latest -products * -requires $component -property installationPath
        if ($vsPath) {
            $candidate = Join-Path $vsPath "VC\Tools\MSVC"
            if (Test-Path $candidate) { return $candidate }
        }
    }
    $fallback = "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Tools\MSVC"
    if (Test-Path $fallback) { return $fallback }
    return $null
}

function Set-MsvcEnv {
    param([string]$TargetArch)
    $env:PATH = $origPath
    $env:INCLUDE = $origInclude
    $env:LIB = $origLib

    $msvcRoot = Find-MsvcRoot -TargetArch $TargetArch
    if (-not $msvcRoot) { return $false }

    $ver = Get-ChildItem $msvcRoot | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ver) { return $false }

    $hostBinDir = if ($hostArch -eq "arm64") { "HostArm64" } else { "Hostx64" }
    $binPath = Join-Path $ver.FullName "bin\$hostBinDir\$TargetArch"
    if (-not (Test-Path (Join-Path $binPath "cl.exe"))) {
        $altBinDir = if ($hostArch -eq "arm64") { "Hostx64" } else { "HostArm64" }
        $altPath = Join-Path $ver.FullName "bin\$altBinDir\$TargetArch"
        if (Test-Path (Join-Path $altPath "cl.exe")) {
            $binPath = $altPath
        } else {
            return $false
        }
    }

    $crtLib = Join-Path $ver.FullName "lib\$TargetArch\libcmt.lib"
    if (-not (Test-Path $crtLib)) { return $false }

    $sdkLibRoot = "C:\Program Files (x86)\Windows Kits\10\Lib"
    $sdkIncRoot = "C:\Program Files (x86)\Windows Kits\10\Include"
    $sdkLibVer = Get-ChildItem $sdkLibRoot -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
    $sdkIncVer = Get-ChildItem $sdkIncRoot -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $sdkLibVer -or -not $sdkIncVer) { return $false }

    $env:PATH = "$binPath;$origPath"
    $env:INCLUDE = "$($ver.FullName)\include;$($sdkIncVer.FullName)\ucrt;$($sdkIncVer.FullName)\um;$($sdkIncVer.FullName)\shared"
    $env:LIB = "$($ver.FullName)\lib\$TargetArch;$($sdkLibVer.FullName)\ucrt\$TargetArch;$($sdkLibVer.FullName)\um\$TargetArch"
    return $true
}

function Find-Iscc {
    $isccCmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    $isccCandidates = @(
        $(if ($isccCmd) { $isccCmd.Source }),
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe",
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")
    ) | Where-Object { $_ -and (Test-Path $_) }
    return ($isccCandidates | Select-Object -First 1)
}

$targets = if ($Arch -eq "both") { @("x64", "arm64") } else { @($Arch) }
$cargoToml = Get-Content "Cargo.toml" -Raw
$appVer = if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') { $Matches[1] } else { "1.3.0" }
$installedRustTargets = & rustup target list --installed

$iscc = if ($Installer) { Find-Iscc } else { $null }
if ($Installer -and -not $iscc) {
    Write-Warning "Inno Setup 6 (ISCC.exe) not found. Skipping installer compilation."
}

foreach ($targetArch in $targets) {
    $rustTarget = if ($targetArch -eq "arm64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }

    if ($installedRustTargets -notcontains $rustTarget) {
        Write-Error "Rust target '$rustTarget' is not installed. Run: rustup target add $rustTarget"
        exit 1
    }

    if (-not (Set-MsvcEnv -TargetArch $targetArch)) {
        if ($targetArch -eq "arm64") {
            Write-Error "MSVC ARM64 build tools (cl.exe / libcmt.lib) not found. Install 'C++ ARM64/ARM64EC build tools' in Visual Studio Installer."
        } else {
            Write-Warning "MSVC x64 build tools not auto-detected; continuing with current environment PATH/LIB."
        }
        if ($targetArch -eq "arm64") { exit 1 }
    }

    if (-not $SkipTests -and $targetArch -eq $hostArch) {
        Write-Host "Running workspace tests ($targetArch / $rustTarget)..."
        cargo test --workspace --target $rustTarget
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } elseif (-not $SkipTests) {
        Write-Host "Skipping runtime tests for cross-compiled target $rustTarget (host is $hostArch)."
    }

    if ($Release) {
        Write-Host "Building release binary ($targetArch / $rustTarget)..."
        cargo build --release -p mdm-app --target $rustTarget
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

        $builtExe = "target\$rustTarget\release\mdm.exe"
        $portableOut = "target\$rustTarget\release\portable-$targetArch-v$appVer.exe"
        Copy-Item -Force $builtExe $portableOut
        Write-Host "Copied portable binary to $portableOut"

        if ($Installer -and $iscc) {
            $sourceExeAbs = (Resolve-Path $builtExe).Path
            Write-Host "Compiling Inno Setup installer ($targetArch)..."
            & $iscc "/DMyAppVersion=$appVer" "/DTargetArch=$targetArch" "/DSourceExe=$sourceExeAbs" "installer\mdm.iss"
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    } elseif ($Installer -and $iscc) {
        $builtExe = "target\$rustTarget\release\mdm.exe"
        if (-not (Test-Path $builtExe) -and $targetArch -eq "x64") {
            $builtExe = "target\release\mdm.exe"
        }
        if (-not (Test-Path $builtExe)) {
            Write-Error "Release binary not found at $builtExe. Run with -Release -Installer."
            exit 1
        }
        $sourceExeAbs = (Resolve-Path $builtExe).Path
        Write-Host "Compiling Inno Setup installer ($targetArch)..."
        & $iscc "/DMyAppVersion=$appVer" "/DTargetArch=$targetArch" "/DSourceExe=$sourceExeAbs" "installer\mdm.iss"
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}

$env:PATH = $origPath
$env:INCLUDE = $origInclude
$env:LIB = $origLib
