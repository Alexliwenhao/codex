# Windows 7 installer helper for Codex CLI.
#
# The main scripts/install/install.ps1 requires PowerShell 5+ / Windows 10
# APIs ([System.Runtime.InteropServices.RuntimeInformation], modern TLS
# defaults, etc.) and cannot run on Windows 7's PowerShell 2.0. This script
# installs a Win7-capable codex.exe that you already built or downloaded, and
# configures the environment needed by the Windows 7 compatibility layer.
#
# Usage (Windows 7, PowerShell 2.0):
#   powershell -ExecutionPolicy Bypass -File install-win7.ps1 -CodexExe C:\path\to\codex.exe
#
# Optional:
#   -InstallDir <dir>   Target directory (default: %LOCALAPPDATA%\Programs\codex\bin)
#   -GuiExe <path>      Window GUI executable to install as codex-win7-gui.exe.
#                       Defaults to codex-win7-gui.exe next to -CodexExe if present.
#   -NoPathUpdate        Do not modify the user PATH
#   -NoShortcuts         Do not create "Codex Win7 GUI" shortcuts
#   -SkipVerify          Do not run `codex --version` after installing
#
# This script intentionally avoids PowerShell 3+ syntax ($PSScriptRoot,
# Get-Content -Raw, [ordered]@{}) and PowerShell 5+ cmdlets, and stays ASCII
# only so Windows 7's PowerShell 2.0 parses it correctly.

param(
    [Parameter(Mandatory = $true)]
    [string]$CodexExe,

    [string]$InstallDir,

    [string]$GuiExe,

    [switch]$NoPathUpdate,

    [switch]$NoShortcuts,

    [switch]$SkipVerify
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = "Stop"

function Write-Step {
    param([string]$Message)
    Write-Host "==> $Message"
}

function Fail {
    param([string]$Message)
    Write-Host "ERROR: $Message" -ForegroundColor Red
    exit 1
}

# [string]::IsNullOrWhiteSpace requires .NET 4.0; Windows 7's PowerShell 2.0
# runs on CLR 2.0 by default, so use a .NET 2.0-compatible check instead.
function Test-IsBlank {
    param([string]$Value)
    return ($null -eq $Value) -or ($Value.Trim().Length -eq 0)
}

if (-not (Test-Path -LiteralPath $CodexExe -PathType Leaf)) {
    Fail "Codex executable not found: $CodexExe"
}

$source = (Resolve-Path -LiteralPath $CodexExe).Path
if ([System.IO.Path]::GetExtension($source) -ne ".exe") {
    Fail "Expected a .exe file, got: $source"
}

$guiSource = $null
if (-not (Test-IsBlank $GuiExe)) {
    if (-not (Test-Path -LiteralPath $GuiExe -PathType Leaf)) {
        Fail "GUI executable not found: $GuiExe"
    }
    $guiSource = (Resolve-Path -LiteralPath $GuiExe).Path
} else {
    $siblingGui = Join-Path (Split-Path -Parent $source) "codex-win7-gui.exe"
    if (Test-Path -LiteralPath $siblingGui -PathType Leaf) {
        $guiSource = $siblingGui
    }
}
if (($null -ne $guiSource) -and ($guiSource -ieq $source)) {
    $guiSource = $null
}

if (Test-IsBlank $InstallDir) {
    $base = $env:LOCALAPPDATA
    if (Test-IsBlank $base) {
        $base = Join-Path $env:USERPROFILE "AppData\Local"
    }
    $InstallDir = Join-Path $base "Programs\codex\bin"
}

if (-not (Test-Path -LiteralPath $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir | Out-Null
}

$target = Join-Path $InstallDir "codex.exe"
Write-Step "Installing Codex to $target"
Copy-Item -LiteralPath $source -Destination $target -Force

$guiTarget = $null
if ($null -ne $guiSource) {
    $guiTarget = Join-Path $InstallDir "codex-win7-gui.exe"
    Write-Step "Installing Codex Win7 GUI to $guiTarget"
    Copy-Item -LiteralPath $guiSource -Destination $guiTarget -Force
}

if (-not $SkipVerify) {
    Write-Step "Verifying installation"
    try {
        $versionOutput = & $target --version 2>&1
        if ($LASTEXITCODE -ne 0) {
            Write-Host "WARNING: '$target --version' exited with code $LASTEXITCODE." -ForegroundColor Yellow
            Write-Host "         Make sure this codex.exe was built for Windows 7 (Rust <= 1.77 / Win7 lite build)." -ForegroundColor Yellow
            Write-Host "         See docs\win7.md and WIN7_PORTING_ANALYSIS.md for details." -ForegroundColor Yellow
        } else {
            Write-Host ($versionOutput | Out-String).Trim()
        }
    } catch {
        Write-Host "WARNING: could not run '$target --version': $($_.Exception.Message)" -ForegroundColor Yellow
        Write-Host "         Make sure this codex.exe was built for Windows 7 (Rust <= 1.77 / Win7 lite build)." -ForegroundColor Yellow
    }
}

if (-not $NoPathUpdate) {
    Write-Step "Updating user PATH"
    $userPath = [Environment]::GetEnvironmentVariable("PATH", "User")
    if ($null -eq $userPath) { $userPath = "" }

    $entries = @()
    foreach ($entry in ($userPath -split ';')) {
        $trimmed = $entry.Trim()
        if ($trimmed.Length -gt 0) { $entries += $trimmed }
    }

    $alreadyPresent = $false
    foreach ($entry in $entries) {
        if ($entry.TrimEnd('\') -ieq $InstallDir.TrimEnd('\')) {
            $alreadyPresent = $true
            break
        }
    }

    if (-not $alreadyPresent) {
        if ($entries.Length -gt 0) {
            $newPath = ($entries -join ';') + ';' + $InstallDir
        } else {
            $newPath = $InstallDir
        }
        [Environment]::SetEnvironmentVariable("PATH", $newPath, "User")
        Write-Host "Added $InstallDir to the user PATH. Open a new terminal to use 'codex'."
    } else {
        Write-Host "$InstallDir is already on the user PATH."
    }
}

if (($null -ne $guiTarget) -and (-not $NoShortcuts)) {
    Write-Step "Creating shortcuts"
    try {
        $wsh = New-Object -ComObject WScript.Shell
        $links = @()
        $programs = [Environment]::GetFolderPath("Programs")
        $desktop = [Environment]::GetFolderPath("Desktop")
        if (-not (Test-IsBlank $programs)) {
            $links += (Join-Path $programs "Codex Win7 GUI.lnk")
        }
        if (-not (Test-IsBlank $desktop)) {
            $links += (Join-Path $desktop "Codex Win7 GUI.lnk")
        }
        foreach ($lnk in $links) {
            $shortcut = $wsh.CreateShortcut($lnk)
            $shortcut.TargetPath = $guiTarget
            $shortcut.WorkingDirectory = $InstallDir
            $shortcut.Description = "Codex Win7 GUI (chat window for codex-win7-lite)"
            $shortcut.Save()
            Write-Host "Created shortcut: $lnk"
        }
    } catch {
        Write-Host "WARNING: could not create shortcuts: $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

Write-Step "Windows 7 environment notes"
if ($null -ne $guiTarget) {
    Write-Host "  * A native window GUI was installed as codex-win7-gui.exe."
    Write-Host "    Double-click the 'Codex Win7 GUI' shortcut (Desktop / Start Menu),"
    Write-Host "    or run `"$guiTarget`" directly."
}
Write-Host "  * The interactive TUI needs an ANSI-capable terminal on Windows 7:"
Write-Host "      - ConEmu (set ConEmuANSI=ON, which ConEmu does by default), or"
Write-Host "      - ANSICON (https://github.com/adoxa/ansicon), or"
Write-Host "      - use 'codex exec' for non-interactive runs, which works in conhost."
Write-Host "  * The Windows sandbox, code mode, and Desktop app are unavailable on Windows 7."
Write-Host "  * Set CODEX_HOME to change the configuration directory (default: %USERPROFILE%\.codex)."
Write-Host ""
Write-Host "Installed Codex to $target"
if ($null -ne $guiTarget) {
    Write-Host "Installed Codex Win7 GUI to $guiTarget"
}
