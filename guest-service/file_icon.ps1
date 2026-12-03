# Draws the icon of the program named in the WAM_ICON_PATH environment variable
# (the path comes this way, never inside the script's text, so nothing in it can
# run as code). Prints the PNG as base64, or nothing when the file has no icon.
# Needs icons.ps1 in front of it (see apps.go).
$png = Get-IconFromFile $env:WAM_ICON_PATH 0
if ($png) { [Console]::Out.Write($png) }
