# Windows validation

AGENTS.md says a platform capability is *supported* only after it runs on real
hardware. This file is the checklist that turns that rule into something a
tester can execute, and a record of what is still unverified.

The Windows code compiles for `x86_64-pc-windows-msvc` and passes clippy and the
test suite in CI, but nothing in it has been exercised on a Windows machine.
Treat every row below as unverified until someone writes a date next to it.

## Build

```powershell
# From the repository root, in a Developer PowerShell for VS.
cargo build --release --locked --bin panban

# Or take the installer the release workflow builds:
# PanBan-<version>-setup.exe (per-user, LocalAppData, no elevation).
```

`cargo check --target x86_64-pc-windows-msvc` also works from macOS and is what
local review uses; it proves the code compiles for the target, nothing more.

## Checklist

Record pass/fail and the Windows build number (`winver`) beside each row. A row
that has never been run stays blank, not "looks fine".

| # | Capability | How to test | Expected | Known risk | Result |
| - | ---------- | ----------- | -------- | ---------- | ------ |
| 1 | Launch | Double-click the exe, then double-click it again | One window, one tray icon; the second launch raises the first | `instance.rs` uses `CreateMutexW("Local\\PanBanSingleInstance")` and raises the window with `FindWindowW` on the title `WINDOW_TITLE` | |
| 2 | Frameless shell | Look at the window frame | No native title bar; the GPUI panel is the whole window | `make_frameless` is a no-op on Windows because GPUI already creates the window without chrome | |
| 3 | Rounded corners | Look at the window corners on Windows 10 and 11 | Win 11: system-rounded. Win 10: GPUI-drawn corners only | `set_corner_radius` is a no-op on Windows; there is no public per-window API on Win10 | |
| 4 | Always on top | Toggle in settings, click another window | PanBan stays above it | `SetWindowPos(HWND_TOPMOST)`, no risk expected | |
| 5 | **Whole-window opacity** | Drag the opacity slider to 50% | The whole window (including GPUI's surface) fades | **Highest risk.** `set_opacity` adds `WS_EX_LAYERED` + `SetLayeredWindowAttributes(LWA_ALPHA)`. GPUI renders through `WS_EX_NOREDIRECTIONBITMAP` + DirectComposition; whether DWM applies layered alpha to that surface is untested. If it does not, do **not** patch GPUI's renderer — report it. | |
| 6 | **Click-through** | Enable it, click the window | Clicks reach the app underneath; PanBan keeps drawing | `WS_EX_TRANSPARENT` + `WS_EX_LAYERED`. The style write and `SWP_FRAMECHANGED` are the risk, not the flag | |
| 7 | **Recovery from click-through** | With click-through on, press `Ctrl+Shift+Space` | Click-through turns off and the window comes forward | **Safety-critical.** If the hotkey fails, the tray menu is the only way out (`点击穿透` unchecked). Test both | |
| 8 | **Tray menu** | Right-click the notification icon | Menu appears at the cursor, on top of other windows | **Classic Win32 pitfall:** `SetForegroundWindow` + `TrackPopupMenu(TPM_RETURNCMD)` + `PostMessageW(WM_NULL)`. If the menu does not dismiss on outside clicks, this trio is why | |
| 9 | Tray menu checkmarks | Toggle a setting from the tray | The checkmark reflects the new state on the next open | The menu is rebuilt per right-click from `menu_state()`, so this should hold | |
| 10 | Tray icon cleanup | Quit from the tray | The icon disappears immediately | `TrayRegistration::drop` posts `WM_DESTROY` and joins the tray thread; a panic there would leave a ghost icon | |
| 11 | **Global hotkey** | Press `Ctrl+Shift+Space` from another app | The window appears | `RegisterHotKey` on a `HWND_MESSAGE` window owned by its own thread; `WM_HOTKEY` is dispatched there and only enqueues a `PlatformEvent` | |
| 12 | Hotkey conflict | Start another app that owns `Ctrl+Shift+Space`, then PanBan | PanBan starts; settings shows the shortcut error | `HotkeyError::Rejected` is surfaced through `hotkey_error` | |
| 13 | Drag the window | Drag the title area | The window follows the cursor | GPUI owns the drag (`app_owns_titlebar_drag`); `platform` adds no native loop | |
| 14 | Resize | Drag an edge | The window resizes, and the size is remembered after restart | GPUI + `window_state` table | |
| 15 | DPI 100% / 150% | Move the window between monitors with different scaling | Text and hit targets stay consistent | GPUI handles scaling; the frame is stored in logical points | |
| 16 | Launch at login | Enable it, sign out and back in | PanBan starts | Writes `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\\PanBan` | |
| 17 | Launch-at-login truth | Delete the Run value by hand, restart the app | The switch reads off | The registry is the source of truth and is reconciled on startup | |
| 18 | Update check | Settings → 检查更新 | "已是最新" or an available version | The check is network-only and platform-neutral | |
| 19 | Update install | n/a | There is **no** in-app install on Windows | `installer::windows` reports `supports_in_place_install() == false`, so the button is never offered. Do not flip that flag without rows 19–20 passing | |
| 20 | Data and logs | After a run, look at the paths | `%APPDATA%\\PanBan\\panban.sqlite3`, `%LOCALAPPDATA%\\PanBan\\logs\\panban.log` | | |
| 21 | Watchlist survives an update | Install a newer build over the old one | Rows and settings are intact | The data lives outside the install directory | |
| 22 | No console flash | Launch from Explorer (release build) | No console window appears | `windows_subsystem = "windows"` on release builds only | |
| 23 | Offline start | Disable the network, start PanBan | The window opens, the footer reports the failure honestly | Providers fail into `MarketError`; the UI shows a state instead of a blank | |

## What must not be claimed until the rows pass

- The README's Windows support note (currently: the installer is provided but
  not yet validated).
- Any capability badge or release note that says Windows is supported.
- `WindowsInstaller::supports_in_place_install` must stay `false`. Flipping it
  makes the settings window offer an install path that has never run, and a
  half-applied update is worse than no update.

## Recording a result

Add the Windows build number and the date to the row, and commit the table with
the change that fixed whatever failed:

```
| 5 | Whole-window opacity | ... | ... | ... | pass, Win 11 23H2 22631.4460, 2026-01-15 |
```

Only after every row passes should `AGENTS.md`'s last line
("Windows code is compile-checked only until it runs there") be deleted.
