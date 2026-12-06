<p align="center"><img src="docs/screenshots/5_home_fixed.png" width="720" alt="BubbyStick"></p>

# BubbyStick

**Stick drift fixer for Windows. Made for Oculus Rift S Touch controllers, and works with almost any controller.**

> ## ⚠️ Beta: needs testers
> This is the first release and it **hasn't been fully tested on real hardware yet**. Here's what is confirmed:
> - The SteamVR add-on loads in real SteamVR and finds real Rift S controllers.
> - Live stick values show up in the app.
> - The drift math, the scan flow and the whole UI pass automated tests, including a fake-SteamVR test and a memory leak soak test.
>
> The developer's own Rift S sticks were too broken to judge whether the fix *feels* good in games. **Please try it and [open an issue](../../issues)** with:
> - your controller model and the results screen (a screenshot is great)
> - whether drift was gone in game, and how the stick felt
> - anything that broke
>
> If something goes wrong, **Settings → Revert everything** puts everything back to stock.

The Rift S has no deadzone setting, so a worn thumbstick keeps walking or turning you in VR games. BubbyStick scans your sticks, measures how bad the drift is, and fixes it for you: it re-centers the stick and adds a smart round deadzone, then stretches the rest of the range back out so you still get full speed.

- 🎮 **Auto-detects** Rift S / Oculus Touch / other SteamVR controllers, plus Xbox, PlayStation and generic USB/Bluetooth pads
- 🧪 **20-second guided scan**: hands off, spin full circles, let go
- 📊 **Shows how much drift it fixed** as a percentage, with a rating for each stick
- 🔧 **Fixes it automatically**, and you can fine-tune with sliders if you want
- 🛟 **Rescue mode for badly worn sticks**: blocks the directions the drift pulls toward, or locks the stick to forward only or turn only, so a dead stick is still usable
- 🏃 **Walk mode**: walk in VR by swinging your arms or running in place. Punches, sword swings and ducking never move you
- 🛑 **Tells you when a stick is too worn** to fix, with a **Find Parts Online** button
- ♻️ **One-click revert** that puts everything back to stock
- 🪶 Written in Rust: one ~16 MB exe that uses little CPU

## How the fix works

| Controller | Where the fix runs | App needs to stay open? |
|---|---|---|
| **VR (Rift S, Touch, Index, any SteamVR controller)** | A small SteamVR add-on (`00bubbystick`) fixes stick values inside SteamVR before any game sees them | **No.** It's permanent until you revert |
| **VR games on Meta's own runtime (OpenXR games when Meta/Oculus is the active OpenXR runtime)** | A small OpenXR layer fixes thumbstick values inside the game's OpenXR calls. It turns itself off under SteamVR so sticks are never fixed twice | **No** |
| **Normal pads (Xbox, PS, generic)** | BubbyStick reads the real pad, fixes it, and sends a virtual Xbox pad ([ViGEmBus](https://github.com/nefarius/ViGEmBus)). [HidHide](https://github.com/nefarius/HidHide) hides the real pad from games | **Yes**, minimized to the tray. It starts with Windows automatically |

The VR add-on doesn't touch game files, so it's safe with anti-cheat. It never adds devices; it only adjusts thumbstick X/Y values from other drivers.

## Screenshots

| Scan | Results | Settings |
|---|---|---|
| ![scan](docs/screenshots/3_scan_spin.png) | ![results](docs/screenshots/4_results.png) | ![settings](docs/screenshots/6_settings.png) |

## Install & use

1. Download `BubbyStick.exe` from [Releases](../../releases) and run it. It installs itself like a normal app (Start menu, Desktop icon, and **Settings → Apps** with Uninstall). No admin needed.
2. **VR:** install [SteamVR](https://store.steampowered.com/app/250820/SteamVR/) and run it once. In BubbyStick, click **Set up VR**; SteamVR restarts and your controllers appear.
3. **Normal pads:** install [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases) and [HidHide](https://github.com/nefarius/HidHide/releases) (both free).
4. Click **Scan drift** and follow the steps. Good fixes apply as soon as the scan finishes.

Scan tips for VR:
- Set the controllers down with the **sticks facing up** and nothing touching them.
- **Don't open the Meta/Oculus menu** during the scan. While it's open, SteamVR gets zeros instead of your real stick values.
- You don't need to wear the headset, but Meta Horizon Link and SteamVR must be running.

Ratings:

| Rating | Meaning |
|---|---|
| ✅ No drift | Stick is healthy, nothing changed |
| 🟢 Fixed | Small drift, should feel normal |
| 🟡 Fixed, small tradeoff | Bigger drift; a slightly larger deadzone ignores tiny moves near the center |
| 🛟 Rescue mode | Too worn for a normal fix, but drift goes mostly one way. A Rescue mode is applied automatically (see below) |
| 🔴 Too worn | Software can't fix it well, and no Rescue mode fits. The fix is **not** applied automatically (the stick could feel dead); you can click **Apply anyway**. The app also offers **Find Parts Online** |

## Rescue mode (for really bad drift)

Some sticks drift so badly that a normal deadzone would have to cover most of the stick. Rescue mode gives up some directions so the drift can't reach the game at all. The scan tests every mode against your stick and only offers the ones that block at least 97% of the drift. It picks the best one for you, and you can switch any time on the results screen or in Settings.

| Mode | What works | Good for |
|---|---|---|
| **Block drift side** | Every direction except the slice your drift points at | Drift that pulls one way (the usual case). Picked first when it fits |
| **Forward only** | Only pushing up | Left stick: walk with it, turn and back up with the right stick |
| **Turn only** | Only left and right | Right stick: snap or smooth turning |
| **Push to go** | Only hard pushes, at full speed | Small drift in every direction |

The orange shape on the 3D stick shows where the stick does nothing.

<p align="center"><img src="docs/screenshots/7_rescue_results.png" width="600" alt="Rescue mode results"></p>

## Walk mode

Turn arm swinging or jogging on the spot into left-stick movement, in any game with smooth walking.

| Setting | Options |
|---|---|
| How | **Swing arms** (faster swing = run) or **Run in place** (head bounce sets speed) |
| When | **Always** (gesture), or only while holding the **left/right grip** |
| Direction | **Where you look** or **where your hands point** |
| Speed | Sensitivity and top speed sliders |

It only reacts to a real walking rhythm: one-arm swings, punches, two-handed moves, ducking and tracking glitches don't move you. Your real left stick still works on top. It runs inside the SteamVR add-on and the OpenXR layer, so it costs almost nothing.

<p align="center"><img src="docs/screenshots/10_walk_mode.png" width="600" alt="Walk mode"></p>

## Limits

- The VR fix covers **SteamVR games** and **OpenXR games on the Meta runtime**. Older Oculus-SDK-only games (pre-OpenXR Oculus Store titles) aren't covered.
- Scan your sticks once with SteamVR running. The fix is saved per hand, so OpenXR games on the Meta runtime use it too.
- If HidHide can't hide an Xbox pad that uses XInput, games may see both the real pad and the fixed pad. Pick the fixed one in game, or use Steam Input's deadzone for that pad.
- Two identical pads of the same model share one fix.

## Build from source

Requirements: Windows 10/11, [Rust](https://rustup.rs), and Visual Studio 2022+ with C++ tools.

```powershell
powershell -ExecutionPolicy Bypass -File driver\build.ps1 -test   # builds the SteamVR driver + runs fake-SteamVR tests
cd app
cargo test                                                         # math, layout and headless UI flow tests
cargo build --release                                              # target\release\bubbystick.exe (driver is embedded)
```

`tools\soak.ps1` runs the app against a fake drifting Rift S and logs memory over time to check for leaks.

## Project layout

```
app/      Rust app (egui UI, scan + analysis, tray, gamepad fixer)
driver/   SteamVR driver (C++): hooks IVRDriverInput thumbstick updates, applies the fix, shares raw values
driver/xr/   OpenXR API layer (C++): same fix for OpenXR games on Meta/Oculus runtime
driver/test/fake_steamvr.cpp   fake SteamVR host used for automated driver tests
driver/test/fake_openxr.cpp    fake OpenXR loader + runtime used for automated layer tests
tools/    soak test
```

## Credits

- [OpenVR](https://github.com/ValveSoftware/openvr) driver header (BSD-3, Valve)
- [OpenXR SDK](https://github.com/KhronosGroup/OpenXR-SDK) headers (Apache-2.0, Khronos)
- [egui/eframe](https://github.com/emilk/egui), [gilrs](https://gitlab.com/gilrs-project/gilrs), [tray-icon](https://github.com/tauri-apps/tray-icon), [vigem-client](https://github.com/CasualX/vigem-client)
- [ViGEmBus](https://github.com/nefarius/ViGEmBus) and [HidHide](https://github.com/nefarius/HidHide) by Nefarius

MIT License.
