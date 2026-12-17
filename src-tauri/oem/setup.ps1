# WinApps-Manager: prepares this Windows machine so apps open in their own
# windows on the Linux desktop. Runs once, at the end of Windows setup.
#   - lets Remote Desktop run any program, not only a fixed list
#   - stops Windows signing in by itself at its own screen (see below)
#   - installs the guest service (tells the app how the machine is doing)
#   - gives the guest service the token that only the app knows
#   - syncs the clock
$ErrorActionPreference = 'Continue'

$source = $PSScriptRoot
$program = Join-Path $env:ProgramFiles 'WinApps-Manager'
$data = Join-Path $env:ProgramData 'WinApps-Manager'
$task = 'WinApps-Manager guest service'
$port = 7148

function Step($text) { Write-Output ("[{0}] {1}" -f (Get-Date -Format 'HH:mm:ss'), $text) }

function Set-RegistryValue($path, $name, $value) {
    if (-not (Test-Path $path)) { New-Item -Path $path -Force | Out-Null }
    New-ItemProperty -Path $path -Name $name -Value $value -PropertyType DWord -Force | Out-Null
}

Step 'Remote Desktop and RemoteApp'
$terminalServer = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'
Set-RegistryValue $terminalServer 'fDenyTSConnections' 0
Set-RegistryValue "$terminalServer\WinStations\RDP-Tcp" 'UserAuthentication' 1
Set-RegistryValue 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Terminal Server\TSAppAllowList' 'fDisabledAllowList' 1
Set-RegistryValue 'HKLM:\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services' 'fAllowUnlistedRemotePrograms' 1
Set-RegistryValue 'HKLM:\SYSTEM\CurrentControlSet\Control\Keyboard Layout' 'IgnoreRemoteKeyboardLayout' 1
# No "choose a network location" question blocking the first sign-in.
New-Item -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\Network\NewNetworkWindowOff' -Force | Out-Null

Step 'Firewall'
netsh advfirewall firewall set rule group="remote desktop" new enable=Yes | Out-Null
netsh advfirewall firewall delete rule name="$task" | Out-Null
netsh advfirewall firewall add rule name="$task" dir=in action=allow protocol=TCP localport=$port | Out-Null

Step 'Guest service files'
New-Item -ItemType Directory -Path $program, $data -Force | Out-Null
Copy-Item (Join-Path $source 'guest-service.exe') (Join-Path $program 'guest-service.exe') -Force
$tokenFile = Join-Path $data 'token.txt'
Copy-Item (Join-Path $source 'token.txt') $tokenFile -Force
# Only the system and administrators may read the token.
icacls $tokenFile /inheritance:r /grant:r 'SYSTEM:(F)' 'Administrators:(F)' | Out-Null

Step 'Guest service task'
$action = New-ScheduledTaskAction -Execute (Join-Path $program 'guest-service.exe') -Argument "-listen :$port"
$trigger = New-ScheduledTaskTrigger -AtStartup
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 `
    -RestartInterval (New-TimeSpan -Minutes 1) -StartWhenAvailable -AllowStartIfOnBatteries
Register-ScheduledTask -TaskName $task -Action $action -Trigger $trigger -Settings $settings `
    -User 'SYSTEM' -RunLevel Highest -Force | Out-Null
Start-ScheduledTask -TaskName $task

Step 'Clock'
w32tm /resync /force | Out-Null

# The installer makes Windows sign this account in at its own screen every time
# it starts. With someone signed in there, opening a program in its own window
# makes Windows ask "Another user is signed in. Do you want to sign in anyway?",
# which nothing can answer, so the program never opens. Without the automatic
# sign-in the screen waits at the sign-in page, and every program opens in the
# one Remote Desktop session they share.
Step 'Sign-in at the console'
Set-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon' -Name 'AutoAdminLogon' -Value '0'

Step 'Done'
# Last: sign out of the screen the installer signed in, which ends this script.
shutdown.exe /l
