# WinApps-Manager: replaces the WinApps service in this Windows machine with the
# copy that sits next to this file. Run it in a PowerShell window opened as
# administrator. It stops the service, copies the new program over the old one
# and starts the service again.
$ErrorActionPreference = 'Stop'
$task = 'WinApps-Manager guest service'
$target = Join-Path $env:ProgramFiles 'WinApps-Manager\guest-service.exe'
$new = Join-Path $PSScriptRoot 'guest-service.exe'

if (-not (Test-Path $new)) { throw "guest-service.exe is not next to this file ($PSScriptRoot)." }
if (-not (Test-Path $target)) { throw "The WinApps service is not installed at $target." }

Stop-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2
Copy-Item $new $target -Force
Start-ScheduledTask -TaskName $task
Write-Output 'The WinApps service was updated and started. You can close this window.'
