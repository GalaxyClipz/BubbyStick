# Memory leak soak test: fake drifting Rift S + BubbyStick for N minutes.
# Prints memory every 15 s. Leak = memory keeps climbing.
param([int]$Minutes = 5)
$root = Split-Path $PSScriptRoot
$secs = $Minutes * 60 + 30
Get-Process bubbystick, fake_steamvr -ErrorAction SilentlyContinue | Stop-Process -Force
$fake = Start-Process "$root\driver\obj\fake_steamvr.exe" -ArgumentList "`"$root\driver\00bubbystick\bin\win64\driver_00bubbystick.dll`" $secs" -PassThru -WindowStyle Hidden
Start-Sleep 2
$env:BUBBYSTICK_NO_INSTALL = "1"   # do not self-install the test build
$app = Start-Process "$root\app\target\release\bubbystick.exe" -PassThru
Start-Sleep 5
"time   app_MB  app_handles  app_threads  driver_host_MB"
$rows = @()
for ($i = 0; $i -le $Minutes * 4; $i++) {
    $app.Refresh(); $fake.Refresh()
    $r = [pscustomobject]@{ t = $i * 15; app = [math]::Round($app.PrivateMemorySize64 / 1MB, 2); h = $app.HandleCount; th = $app.Threads.Count; drv = [math]::Round($fake.PrivateMemorySize64 / 1MB, 2) }
    $rows += $r
    "{0,4}s  {1,7}  {2,11}  {3,11}  {4,14}" -f $r.t, $r.app, $r.h, $r.th, $r.drv
    if ($i -lt $Minutes * 4) { Start-Sleep 15 }
}
$first = $rows[2]; $last = $rows[-1]   # skip warm-up
"growth after warm-up: app {0:+0.00;-0.00} MB, handles {1:+0;-0}, driver host {2:+0.00;-0.00} MB" -f ($last.app - $first.app), ($last.h - $first.h), ($last.drv - $first.drv)
Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
Stop-Process -Id $fake.Id -Force -ErrorAction SilentlyContinue
