# Remove every BubbyStick build + leftovers so you can install fresh. No admin needed.
$ErrorActionPreference = 'SilentlyContinue'
function Ok($m) { Write-Host "  OK  $m" -ForegroundColor Green }
$local = $env:LOCALAPPDATA; $roam = $env:APPDATA
$inst = "$local\Programs\BubbyStick\BubbyStick.exe"

Write-Host "`nCleaning BubbyStick..." -ForegroundColor Cyan
Get-Process bubbystick | Stop-Process -Force; Start-Sleep 1; Ok 'Closed BubbyStick'

# 1. proper uninstall first (gives sticks back to Windows, removes SteamVR part)
$exe = @($inst, "$PSScriptRoot\..\BubbyStick.exe") | ? { Test-Path $_ } | select -First 1
if ($exe) {
    Write-Host '  ...click OK on the BubbyStick message' -ForegroundColor Yellow
    Start-Process $exe -ArgumentList '--uninstall' -Wait; Start-Sleep 3; Ok 'Ran BubbyStick uninstall'
}

# 2. sweep anything an old build left behind
$vrp = Get-Content "$local\openvr\openvrpaths.vrpath" -Raw | ConvertFrom-Json
foreach ($rt in $vrp.runtime) {
    $reg = Join-Path $rt 'bin\win64\vrpathreg.exe'
    foreach ($d in $vrp.external_drivers) { if ($d -match 'bubbystick') { & $reg removedriver $d | Out-Null } }
}
Ok 'SteamVR driver unregistered'
foreach ($d in "$local\Programs\BubbyStick", "$local\BubbyStick", "$roam\BubbyStick") { Remove-Item $d -Recurse -Force }
Ok 'App + settings folders removed'
$xr = 'HKCU:\Software\Khronos\OpenXR\1\ApiLayers\Implicit'
(Get-Item $xr).Property | ? { $_ -match 'bubbystick' } | % { Remove-ItemProperty $xr -Name $_ }
Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name BubbyStick
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\BubbyStick' -Recurse -Force
Ok 'Registry entries removed (OpenXR layer, autostart, Apps entry)'
Remove-Item "$roam\Microsoft\Windows\Start Menu\Programs\BubbyStick.lnk", ([Environment]::GetFolderPath('Desktop') + '\BubbyStick.lnk') -Force
Get-ChildItem "$env:USERPROFILE\Downloads" -Filter 'BubbyStick*.exe' | Remove-Item -Force
Ok 'Shortcuts + old downloads removed'

Write-Host "`nAll clean. Download the new BubbyStick.exe and open it:" -ForegroundColor Cyan
Write-Host '  https://github.com/GalaxyClipz/BubbyStick/releases/tag/v0.4.1-beta'
