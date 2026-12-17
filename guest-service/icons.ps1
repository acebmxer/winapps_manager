# Shared by the scripts that run inside Windows (see apps.go): draws the icon of
# a program as a 64 by 64 PNG. Not run alone; it is put in front of the scripts
# that use it.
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
