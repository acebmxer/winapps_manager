# Lists the programs in the Start menu (for every user of this machine) and
# draws each one's icon. Prints one line: the answer as JSON, in UTF-8, as
# base64, so no language or code page can garble a name.
$ErrorActionPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class WamIcons {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern uint PrivateExtractIcons(string file, int index, int cx, int cy, IntPtr[] icons, uint[] ids, uint count, uint flags);
    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr icon);
}
'@

# A 64 by 64 PNG of the icon in $file at $index, or $null.
function Get-IconFromFile($file, $index) {
    $path = [Environment]::ExpandEnvironmentVariables($file).Trim('"')
    if (-not $path -or -not (Test-Path -LiteralPath $path -PathType Leaf)) { return $null }
    $handles = New-Object IntPtr[] 1
    $ids = New-Object uint32[] 1
    $count = [WamIcons]::PrivateExtractIcons($path, $index, 64, 64, $handles, $ids, 1, 0)
    if ($count -lt 1 -or $handles[0] -eq [IntPtr]::Zero) { return $null }
    try {
        $bitmap = [System.Drawing.Icon]::FromHandle($handles[0]).ToBitmap()
        $stream = New-Object System.IO.MemoryStream
        $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
        return [Convert]::ToBase64String($stream.ToArray())
    } finally {
        [void][WamIcons]::DestroyIcon($handles[0])
    }
}

# The shortcut's own icon first, then the program's.
function Get-AppIcon($iconLocation, $target) {
    if ($iconLocation) {
        $comma = $iconLocation.LastIndexOf(',')
        $index = 0
        $file = $iconLocation
        if ($comma -ge 0 -and [int]::TryParse($iconLocation.Substring($comma + 1), [ref]$index)) { $file = $iconLocation.Substring(0, $comma) }
        $png = Get-IconFromFile $file $index
        if ($png) { return $png }
    }
    return Get-IconFromFile $target 0
}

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
        }
    }
}
Use-Profile $null
$json = ConvertTo-Json -InputObject @($found) -Compress -Depth 3
[Console]::Out.Write([Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($json)))
