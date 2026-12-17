# Lists the apps that came from the Microsoft Store, and the ones Windows ships
# in the same form (Calculator, Photos, ...), when they have a Start menu entry.
# Defines Get-StoreApps. Not run alone: it goes after icons.ps1 (which loads
# System.Drawing) and in front of scan_apps.ps1 (see apps.go).
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class WamStrings {
    [DllImport("shlwapi.dll", CharSet = CharSet.Unicode)]
    public static extern int SHLoadIndirectString(string source, StringBuilder output, int size, IntPtr reserved);
}
'@

# A name from a manifest. "ms-resource:..." points into the package's own
# translations, which Windows reads out for the language it runs in. The guest
# service runs as SYSTEM, which has no app language of its own: a lookup by
# package name finds nothing there, but one that names the package's
# resources.pri file works for any account. Which of the three spellings the
# package's file answers to differs from package to package.
function Resolve-PackageText($package, $text) {
    if (-not $text) { return $null }
    if ($text -notlike 'ms-resource:*') { return $text }
    $key = $text.Substring('ms-resource:'.Length)
    $trimmed = $key.TrimStart('/')
    $name = $package.Name
    $sources = @()
    if ($package.InstallLocation) { $sources += (Join-Path $package.InstallLocation 'resources.pri') }
    $sources += $package.PackageFullName
    $candidates = @()
    foreach ($source in $sources) {
        $candidates += ('@{' + $source + '?' + $text + '}')
        if ($key -notlike '//*') {
            $candidates += ('@{' + $source + '?ms-resource://' + $name + '/resources/' + $trimmed + '}')
            $candidates += ('@{' + $source + '?ms-resource://' + $name + '/' + $trimmed + '}')
        }
    }
    foreach ($candidate in $candidates) {
        $buffer = New-Object System.Text.StringBuilder 1024
        if ([WamStrings]::SHLoadIndirectString($candidate, $buffer, $buffer.Capacity, [IntPtr]::Zero) -eq 0 -and $buffer.Length -gt 0) {
            return $buffer.ToString()
        }
    }
    return $null
}

# The apps a manifest offers in the Start menu: id, name text, logo file and its
# plain size, background colour.
function Get-ManifestApps($xml) {
    foreach ($application in $xml.SelectNodes("//*[local-name()='Application']")) {
        $visual = $application.SelectSingleNode("*[local-name()='VisualElements']")
        if (-not $visual) { continue }
        if ($visual.GetAttribute('AppListEntry') -eq 'none') { continue }
        $logo = $visual.GetAttribute('Square44x44Logo')
        $size = 44
        if (-not $logo) {
            $logo = $visual.GetAttribute('Square150x150Logo')
            $size = 150
        }
        [pscustomobject]@{
            Id         = $application.GetAttribute('Id')
            Name       = $visual.GetAttribute('DisplayName')
            Logo       = $logo
            LogoSize   = $size
            Background = $visual.GetAttribute('BackgroundColor')
        }
    }
}

# Packages keep each logo as several files ("Logo.scale-200.png",
# "Logo.targetsize-48.png", "Logo.targetsize-48_altform-unplated.png", ...).
# Takes the one with its own background first (the plain files), and of those
# the smallest that is at least 64 pixels, or else the largest.
function Find-LogoFile($folder, $logo, $plainSize) {
    if (-not $logo) { return $null }
    $separator = [string][IO.Path]::DirectorySeparatorChar
    $relative = $logo.Replace('/', $separator).Replace('\', $separator)
    $directory = Split-Path -Parent (Join-Path $folder $relative)
    $stem = [IO.Path]::GetFileNameWithoutExtension($relative)
    $extension = [IO.Path]::GetExtension($relative)
    if (-not (Test-Path -LiteralPath $directory -PathType Container)) { return $null }
    $options = foreach ($file in Get-ChildItem -LiteralPath $directory -File) {
        if ($file.Extension -ne $extension -or -not $file.BaseName.StartsWith($stem, [StringComparison]::OrdinalIgnoreCase)) { continue }
        $rest = $file.BaseName.Substring($stem.Length)
        if ($rest -match '(?i)contrast-') { continue }
        $size = $plainSize
        if ($rest -match '(?i)targetsize-(\d+)') { $size = [int]$Matches[1] }
        elseif ($rest -match '(?i)scale-(\d+)') { $size = [int]($plainSize * [int]$Matches[1] / 100) }
        elseif ($rest -ne '') { continue }
        [pscustomobject]@{
            Path  = $file.FullName
            Plain = if ($rest -match '(?i)altform-') { 1 } else { 0 }
            Big   = if ($size -ge 64) { 0 } else { 1 }
            Order = if ($size -ge 64) { $size } else { -$size }
        }
    }
    $best = @($options | Sort-Object Plain, Big, Order) | Select-Object -First 1
    if ($best) { return $best.Path }
    return $null
}

# A 64 by 64 PNG of the logo file, on the app's background colour, or $null.
function Get-LogoPng($file, $background) {
    $source = $null
    $bitmap = $null
    $graphics = $null
    try {
        $source = [System.Drawing.Image]::FromFile($file)
        $bitmap = New-Object System.Drawing.Bitmap 64, 64
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        if ($background -and $background -ne 'transparent') {
            try { $graphics.Clear([System.Drawing.ColorTranslator]::FromHtml($background)) } catch { }
        }
        $scale = [Math]::Min(64 / $source.Width, 64 / $source.Height)
        $width = [int][Math]::Round($source.Width * $scale)
        $height = [int][Math]::Round($source.Height * $scale)
        $graphics.DrawImage($source, [int]((64 - $width) / 2), [int]((64 - $height) / 2), $width, $height)
        $stream = New-Object System.IO.MemoryStream
        $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
        return [Convert]::ToBase64String($stream.ToArray())
    } catch {
        return $null
    } finally {
        if ($graphics) { $graphics.Dispose() }
        if ($bitmap) { $bitmap.Dispose() }
        if ($source) { $source.Dispose() }
    }
}

# A package's manifest: Windows' own cmdlet first, then the file itself.
function Read-Manifest($package) {
    try {
        $manifest = Get-AppxPackageManifest -Package $package.PackageFullName
        if ($manifest) { return $manifest }
    } catch { }
    try {
        return [xml](Get-Content -LiteralPath (Join-Path $package.InstallLocation 'AppxManifest.xml') -Raw -Encoding UTF8)
    } catch {
        return $null
    }
}

# What the host needs to open a Store app: Explorer opens it by its AppUserModelID.
function Get-StoreApps {
    $seen = @{}
    foreach ($package in @(Get-AppxPackage -AllUsers)) {
        if ($package.IsFramework -or $package.IsResourcePackage -or $package.IsBundle -or -not $package.InstallLocation) { continue }
        # A package set aside for people who have not signed in yet is not installed for anyone.
        $people = @($package.PackageUserInformation)
        if ($people.Count -gt 0 -and -not @($people | Where-Object { "$($_.InstallState)" -eq 'Installed' })) { continue }
        $xml = Read-Manifest $package
        if (-not $xml) { continue }
        foreach ($entry in @(Get-ManifestApps $xml)) {
            $id = "$($package.PackageFamilyName)!$($entry.Id)"
            if (-not $entry.Id -or $seen.ContainsKey($id)) { continue }
            $seen[$id] = $true
            $name = Resolve-PackageText $package $entry.Name
            if (-not $name) { $name = ($package.Name -split '\.')[-1] }
            $logo = Find-LogoFile $package.InstallLocation $entry.Logo $entry.LogoSize
            [pscustomobject]@{
                name    = $name
                path    = Join-Path $env:SystemRoot 'explorer.exe'
                args    = "shell:AppsFolder\$id"
                workdir = ''
                icon    = if ($logo) { Get-LogoPng $logo $entry.Background } else { $null }
                source  = 'store'
            }
        }
    }
}
