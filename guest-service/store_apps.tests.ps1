# Tests for the PowerShell that runs inside Windows (store_apps.ps1 and the
# scripts joined with it). Windows-only calls (Get-AppxPackage, drawing icons)
# cannot run here; what is checked is the reading of manifests, the choice of
# a logo file, and that every script, as the guest service joins them, parses.
#   pwsh -NoProfile -File guest-service/store_apps.tests.ps1
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'store_apps.ps1')
$xml = [xml]@'
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10" xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
  <Applications>
    <Application Id="App" Executable="Calc.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="ms-resource:AppName" Square44x44Logo="Assets\CalculatorAppList.png" Square150x150Logo="Assets\Big.png" BackgroundColor="#0078D7" />
    </Application>
    <Application Id="Hidden"><uap:VisualElements DisplayName="Hidden" Square44x44Logo="Assets\h.png" AppListEntry="none" /></Application>
    <Application Id="Big"><uap:VisualElements DisplayName="Big one" Square150x150Logo="Assets\Big.png" BackgroundColor="transparent" /></Application>
    <Application Id="NoVisual" />
  </Applications>
</Package>
'@
$apps = @(Get-ManifestApps $xml)
if ($apps.Count -ne 2) { throw "expected 2 apps, got $($apps.Count)" }
if ($apps[0].Id -ne 'App' -or $apps[0].Name -ne 'ms-resource:AppName' -or $apps[0].LogoSize -ne 44 -or $apps[0].Background -ne '#0078D7') { throw "first: $($apps[0] | Out-String)" }
if ($apps[1].Id -ne 'Big' -or $apps[1].LogoSize -ne 150 -or $apps[1].Logo -ne 'Assets\Big.png') { throw "second: $($apps[1] | Out-String)" }

$root = Join-Path ([IO.Path]::GetTempPath()) "wam-logos-$PID"
$assets = Join-Path $root 'Assets'
New-Item -ItemType Directory -Path $assets -Force | Out-Null
function Pick($names, $logo = 'Assets\CalculatorAppList.png', $size = 44) {
    Get-ChildItem $assets | Remove-Item
    foreach ($n in $names) { New-Item -ItemType File -Path (Join-Path $assets $n) | Out-Null }
    $found = Find-LogoFile $root $logo $size
    if ($found) { Split-Path -Leaf $found } else { $null }
}
function Expect($got, $want, $what) { if ($got -ne $want) { throw "$what`: got '$got', want '$want'" } else { "ok  $what" } }

Expect (Pick @('CalculatorAppList.scale-100.png','CalculatorAppList.scale-200.png','CalculatorAppList.scale-400.png')) 'CalculatorAppList.scale-200.png' 'the smallest of at least 64 pixels (88)'
Expect (Pick @('CalculatorAppList.scale-100.png','CalculatorAppList.targetsize-48.png','CalculatorAppList.targetsize-256.png')) 'CalculatorAppList.targetsize-256.png' 'a 256 is the only one over 64'
Expect (Pick @('CalculatorAppList.targetsize-24.png','CalculatorAppList.targetsize-48.png')) 'CalculatorAppList.targetsize-48.png' 'all small: the largest'
Expect (Pick @('CalculatorAppList.targetsize-48_altform-unplated.png','CalculatorAppList.targetsize-48.png')) 'CalculatorAppList.targetsize-48.png' 'plain beats unplated'
Expect (Pick @('CalculatorAppList.targetsize-48_altform-unplated.png')) 'CalculatorAppList.targetsize-48_altform-unplated.png' 'unplated when it is all there is'
Expect (Pick @('CalculatorAppList.scale-200_contrast-black.png','CalculatorAppList.scale-200.png')) 'CalculatorAppList.scale-200.png' 'high contrast copies are skipped'
Expect (Pick @('CalculatorAppList.png')) 'CalculatorAppList.png' 'the plain file'
Expect (Pick @('CalculatorAppListBig.png','Other.png')) $null 'other names are not this logo'
Expect (Pick @('calculatorapplist.SCALE-200.PNG')) 'calculatorapplist.SCALE-200.PNG' 'case does not matter'
Expect (Pick @('Big.scale-100.png','Big.scale-200.png') 'Assets/Big.png' 150) 'Big.scale-100.png' '150 base: scale-100 is already 150'
Expect (Pick @() 'Missing\x.png') $null 'a missing folder'
Expect (Pick @('a.png') $null) $null 'no logo named'
Remove-Item -Recurse -Force $root

# Each script as the guest service sends it (apps.go) must be valid PowerShell.
$icons = Get-Content -Raw (Join-Path $PSScriptRoot 'icons.ps1')
$joined = @{
    'the app scan'  = $icons + "`n" + (Get-Content -Raw (Join-Path $PSScriptRoot 'store_apps.ps1')) + "`n" + (Get-Content -Raw (Join-Path $PSScriptRoot 'scan_apps.ps1'))
    'the file icon' = $icons + "`n" + (Get-Content -Raw (Join-Path $PSScriptRoot 'file_icon.ps1'))
}
foreach ($name in $joined.Keys) {
    $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseInput($joined[$name], [ref]$null, [ref]$errors)
    if ($errors.Count -gt 0) { throw "$name does not parse: $($errors | Out-String)" }
    "ok  $name parses"
}
'all passed'
