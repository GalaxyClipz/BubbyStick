# Build BubbyStick SteamVR driver with MSVC (no vcvars needed).
$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$msvc = $null
foreach ($vs in (& $vswhere -all -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)) {
    $d = Get-ChildItem "$vs\VC\Tools\MSVC" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
    if ($d -and (Test-Path "$($d.FullName)\bin\Hostx64\x64\cl.exe")) { $msvc = $d.FullName; break }
}
if (-not $msvc) { throw "MSVC C++ tools not found" }
$kits = "${env:ProgramFiles(x86)}\Windows Kits\10"
$sdk = (Get-ChildItem "$kits\Include" -Directory | Where-Object { Test-Path "$($_.FullName)\um\windows.h" } | Sort-Object Name -Descending | Select-Object -First 1).Name
$env:INCLUDE = "$msvc\include;$kits\Include\$sdk\ucrt;$kits\Include\$sdk\um;$kits\Include\$sdk\shared"
$env:LIB = "$msvc\lib\x64;$kits\Lib\$sdk\ucrt\x64;$kits\Lib\$sdk\um\x64"
$out = "$root\00bubbystick\bin\win64"
New-Item -ItemType Directory -Force $out, "$root\obj" | Out-Null
& "$msvc\bin\Hostx64\x64\cl.exe" /nologo /LD /O2 /MT /EHsc /std:c++17 /W3 /D_CRT_SECURE_NO_WARNINGS /I"$root\include" "$root\src\driver.cpp" /Fo"$root\obj\\" /Fe"$out\driver_00bubbystick.dll" /link shell32.lib ole32.lib
if ($LASTEXITCODE -ne 0) { throw "driver build failed" }
Remove-Item "$out\*.lib", "$out\*.exp" -ErrorAction SilentlyContinue
"built $out\driver_00bubbystick.dll"

# OpenXR layer (fixes sticks on Meta/Oculus runtime)
$xo = "$root\xr\bin"
New-Item -ItemType Directory -Force $xo | Out-Null
& "$msvc\bin\Hostx64\x64\cl.exe" /nologo /LD /O2 /MT /EHsc /std:c++17 /W3 /D_CRT_SECURE_NO_WARNINGS /I"$root\include" "$root\xr\bubbystick_xr_layer.cpp" /Fo"$root\obj\\" /Fe"$xo\bubbystick_xr_layer.dll" /link shell32.lib ole32.lib
if ($LASTEXITCODE -ne 0) { throw "xr layer build failed" }
Remove-Item "$xo\*.lib", "$xo\*.exp" -ErrorAction SilentlyContinue
"built $xo\bubbystick_xr_layer.dll"

# test host (fake SteamVR)
if ($args -contains "-test") {
    & "$msvc\bin\Hostx64\x64\cl.exe" /nologo /O2 /MT /EHsc /std:c++17 /D_CRT_SECURE_NO_WARNINGS /I"$root\include" "$root\test\fake_steamvr.cpp" /Fo"$root\obj\\" /Fe"$root\obj\fake_steamvr.exe" /link shell32.lib ole32.lib
    if ($LASTEXITCODE -ne 0) { throw "test build failed" }
    & "$root\obj\fake_steamvr.exe" "$out\driver_00bubbystick.dll"
    if ($LASTEXITCODE -ne 0) { throw "driver tests failed" }
    & "$msvc\bin\Hostx64\x64\cl.exe" /nologo /O2 /MT /EHsc /std:c++17 /D_CRT_SECURE_NO_WARNINGS /I"$root\include" "$root\test\fake_openxr.cpp" /Fo"$root\obj\\" /Fe"$root\obj\fake_openxr.exe" /link shell32.lib ole32.lib
    if ($LASTEXITCODE -ne 0) { throw "xr test build failed" }
    & "$root\obj\fake_openxr.exe" "$xo\bubbystick_xr_layer.dll"
    if ($LASTEXITCODE -ne 0) { throw "xr layer tests failed" }
}
