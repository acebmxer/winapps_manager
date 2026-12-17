# Lists the programs in the Start menu (for every user of this machine) and
# draws each one's icon. Prints one line: the answer as JSON, in UTF-8, as
# base64, so no language or code page can garble a name.
# Needs icons.ps1 and store_apps.ps1 in front of it (see apps.go).

# The people who have signed in to this machine, the most recent first.
$people = @(Get-ChildItem -LiteralPath (Split-Path $env:PUBLIC) -Directory |
    Where-Object { $_.Name -notin 'Public', 'Default', 'Default User', 'All Users' } |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'NTUSER.DAT') -PathType Leaf } |
    Sort-Object { (Get-Item -LiteralPath (Join-Path $_.FullName 'NTUSER.DAT') -Force).LastWriteTime } -Descending)

# Each place to look, with the user it belongs to. The Start menu shared by all
# users is read as the most recent person: that is who opens its programs.
$places = @([pscustomobject]@{ Root = (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'); Profile = ($people | Select-Object -First 1).FullName })
foreach ($userDir in $people) {
    $places += [pscustomobject]@{ Root = (Join-Path $userDir.FullName 'AppData\Roaming\Microsoft\Windows\Start Menu\Programs'); Profile = $userDir.FullName }
}

# A shortcut may name %LOCALAPPDATA% and the like. This program runs as the
# system, so those must mean the user the shortcut belongs to while it is read.
$userVariables = 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'HOMEDRIVE', 'HOMEPATH'
$original = @{}
foreach ($name in $userVariables) { $original[$name] = [Environment]::GetEnvironmentVariable($name) }
function Use-Profile($profilePath) {
    if (-not $profilePath) { foreach ($name in $userVariables) { [Environment]::SetEnvironmentVariable($name, $original[$name]) }; return }
    $env:USERPROFILE = $profilePath
    $env:APPDATA = Join-Path $profilePath 'AppData\Roaming'
    $env:LOCALAPPDATA = Join-Path $profilePath 'AppData\Local'
    $env:HOMEDRIVE = Split-Path -Qualifier $profilePath
    $env:HOMEPATH = $profilePath.Substring($env:HOMEDRIVE.Length)
}

$shell = New-Object -ComObject WScript.Shell
$found = foreach ($place in $places) {
    if (-not (Test-Path -LiteralPath $place.Root)) { continue }
    Use-Profile $place.Profile
    foreach ($file in Get-ChildItem -LiteralPath $place.Root -Filter '*.lnk' -Recurse -File) {
        $link = $shell.CreateShortcut($file.FullName)
        $target = $link.TargetPath
        # Only programs can open in their own window; links to folders, web
        # pages and documents are left out.
        if (-not $target -or $target -notmatch '\.exe$') { continue }
        [pscustomobject]@{
            name    = $file.BaseName
            path    = $target
            args    = $link.Arguments
            workdir = [Environment]::ExpandEnvironmentVariables($link.WorkingDirectory)
            icon    = Get-AppIcon ([Environment]::ExpandEnvironmentVariables($link.IconLocation)) $target
            source  = 'windows'
        }
    }
}
Use-Profile $null

# The apps from the Store. Failing here must not lose the Start menu's.
$store = @()
try { $store = @(Get-StoreApps) } catch { }
$json = ConvertTo-Json -InputObject (@($found) + $store) -Compress -Depth 3
[Console]::Out.Write([Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($json)))
