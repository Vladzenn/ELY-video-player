# ELY Video Player - System-Wide Installer (Requires Administrator)
# Installs to R:\Apps\VideoPlayer and registers in HKLM so Windows shows ELY in Default Apps.

[CmdletBinding()]
param()

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Error "This installer requires Administrator privileges to register system-wide in HKLM. Please run PowerShell as Administrator."
    exit 1
}

$InstallDir = "R:\Apps\VideoPlayer"
Write-Host "Installing ELY Video Player to $InstallDir..." -ForegroundColor Cyan

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

$SourceDir = $PSScriptRoot
if (-not (Test-Path "$SourceDir\target\release\ely-video-player.exe")) {
    $SourceDir = Split-Path -Parent $PSScriptRoot
}

if (-not (Test-Path "$SourceDir\target\release\ely-video-player.exe")) {
    Write-Error "Could not find release build at target\release\ely-video-player.exe. Please run cargo build --release first."
    exit 1
}

Copy-Item "$SourceDir\target\release\ely-video-player.exe" "$InstallDir\" -Force
Copy-Item "$SourceDir\vendor\libmpv\libmpv-2.dll" "$InstallDir\" -Force

$ExePath = "$InstallDir\ely-video-player.exe"

# 1. Register ProgID in HKLM\Software\Classes
$ProgIdKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\Ely.Video"
New-Item -Path $ProgIdKey -Force | Out-Null
Set-ItemProperty -Path $ProgIdKey -Name "(default)" -Value "ELY Video File"

$IconKey = "$ProgIdKey\DefaultIcon"
New-Item -Path $IconKey -Force | Out-Null
Set-ItemProperty -Path $IconKey -Name "(default)" -Value "$ExePath,0"

$CmdKey = "$ProgIdKey\shell\open\command"
New-Item -Path $CmdKey -Force | Out-Null
Set-ItemProperty -Path $CmdKey -Name "(default)" -Value "`"$ExePath`" `"%1`""

# 2. Register Extensions
$Extensions = @(".mp4", ".mkv", ".avi", ".mov", ".webm", ".flv", ".wmv", ".m4v", ".ts", ".ogv", ".mp3", ".flac", ".wav", ".m4a", ".aac", ".ogg")
foreach ($ext in $Extensions) {
    $ExtKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\$ext"
    New-Item -Path $ExtKey -Force | Out-Null
    Set-ItemProperty -Path $ExtKey -Name "(default)" -Value "Ely.Video"
}

# 3. App Paths
$AppPathKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\ely-video-player.exe"
New-Item -Path $AppPathKey -Force | Out-Null
Set-ItemProperty -Path $AppPathKey -Name "(default)" -Value $ExePath
Set-ItemProperty -Path $AppPathKey -Name "Path" -Value $InstallDir

# 4. Capabilities (Required for Windows Default Apps settings list)
$CapsPath = "SOFTWARE\Clients\Media\ELY Video Player\Capabilities"
$CapsKey = "Registry::HKEY_LOCAL_MACHINE\$CapsPath"
New-Item -Path $CapsKey -Force | Out-Null
Set-ItemProperty -Path $CapsKey -Name "ApplicationName" -Value "ELY Video Player"
Set-ItemProperty -Path $CapsKey -Name "ApplicationDescription" -Value "A fast, native video player built on Rust and mpv."

$FaKey = "Registry::HKEY_LOCAL_MACHINE\$CapsPath\FileAssociations"
New-Item -Path $FaKey -Force | Out-Null
foreach ($ext in $Extensions) {
    Set-ItemProperty -Path $FaKey -Name $ext -Value "Ely.Video"
}

$RegAppsKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\RegisteredApplications"
New-Item -Path $RegAppsKey -Force | Out-Null
Set-ItemProperty -Path $RegAppsKey -Name "ELY Video Player" -Value $CapsPath

# 5. Start Menu Shortcut
$StartMenuDir = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs"
$WScript = New-Object -ComObject WScript.Shell
$Shortcut = $WScript.CreateShortcut("$StartMenuDir\ELY Video Player.lnk")
$Shortcut.TargetPath = $ExePath
$Shortcut.WorkingDirectory = $InstallDir
$Shortcut.Description = "ELY Video Player"
$Shortcut.Save()

# 6. Uninstall Registry Entry
$UninstallKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\ELYVideoPlayer"
New-Item -Path $UninstallKey -Force | Out-Null
Set-ItemProperty -Path $UninstallKey -Name "DisplayName" -Value "ELY Video Player"
Set-ItemProperty -Path $UninstallKey -Name "DisplayVersion" -Value "0.1.0"
Set-ItemProperty -Path $UninstallKey -Name "Publisher" -Value "Ely"
Set-ItemProperty -Path $UninstallKey -Name "InstallLocation" -Value $InstallDir
Set-ItemProperty -Path $UninstallKey -Name "UninstallString" -Value "powershell -Command Remove-Item -Recurse -Force '$InstallDir'"

# 7. Notify Windows Shell
$pinvoke = Add-Type -MemberDefinition '[DllImport("shell32.dll")] public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);' -Name 'Shell32' -Namespace 'PInvoke' -PassThru
$pinvoke::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)

Write-Host "Installation and system-wide registration completed successfully!" -ForegroundColor Green
Write-Host "ELY Video Player is now installed at $InstallDir and registered in Windows Default Apps." -ForegroundColor Green