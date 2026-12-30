# Windows validation

> Reader: whoever changes `platform`, the tray, the hotkey or the installer.
> Read it before: claiming a platform capability, or shipping a release that
> touches platform code.
> Last updated: 2026-12-27. Evidence recorded: 8 of 33 rows.

AGENTS.md says a platform capability is *supported* only after it runs on real
hardware. This file turns that rule into something a tester can execute.

Only 8 of the 33 rows below have a dated Result with a Windows build and
environment (rows 19, 21, 22, 24, 26, 27, 28, 29; 2026-12-19/20/27). The other 25
rows are blank and unverified — including the highest-risk rows: whole-window
opacity (5), click-through (6), recovery from click-through (7), tray menu (8)
and the global hotkey (11).

An unverified row must not be called supported, and statements of Windows
support in README must not be stronger than this table. A blank row is not a
pass and not evidence. Re-run the row on real hardware and record the Windows
build, date and result before claiming it.

The table stays because "it worked once" is not a regression test: run it again
for any change that touches `platform`, the tray, the hotkey or the installer.

## Build

```powershell
# From the repository root, in a Developer PowerShell for VS.
cargo build --release --locked --bin panban-desktop
cargo build --release --locked -p panban-terminal --bin panban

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
| 3 | Rounded corners | Look at the window corners on Windows 10 and 11 | Win 11: system-rounded. Win 10: GPUI-drawn corners only | GPUI owns the rounded surface; there is no separate native radius API | |
| 4 | Always on top | Toggle in settings, click another window | PanBan stays above it | `SetWindowPos(HWND_TOPMOST)`, no risk expected | |
| 5 | **Whole-window opacity** | Drag the opacity slider to 50% | The whole window (including GPUI's surface) fades | **Highest risk.** `set_opacity` adds `WS_EX_LAYERED` + `SetLayeredWindowAttributes(LWA_ALPHA)`. GPUI renders through `WS_EX_NOREDIRECTIONBITMAP` + DirectComposition; whether DWM applies layered alpha to that surface is untested. If it does not, do **not** patch GPUI's renderer — report it. | |
| 6 | **Click-through** | Enable it, click the window | Clicks reach the app underneath; PanBan keeps drawing | `WS_EX_TRANSPARENT` + `WS_EX_LAYERED`. The style write and `SWP_FRAMECHANGED` are the risk, not the flag | |
| 7 | **Recovery from click-through** | Enable click-through, then choose `恢复交互` in the tray | The watchlist appears with click-through off | Also verify recovery via two hotkey presses in row 11 | |
| 8 | **Tray menu** | Right-click the notification icon | Monochrome icon, menu at the cursor, status visible only inside the open menu | **Classic Win32 pitfall:** `SetForegroundWindow` + `TrackPopupMenu(TPM_RETURNCMD)` + `PostMessageW(WM_NULL)`. If the menu does not dismiss on outside clicks, this trio is why | |
| 9 | Tray menu checkmarks | Toggle a setting from the tray | The checkmark reflects the new state on the next open | The menu is rebuilt per right-click from `menu_state()`, so this should hold | |
| 10 | Tray icon cleanup | Quit from the tray | The icon disappears immediately | `TrayRegistration::drop` posts `WM_DESTROY` and joins the tray thread; a panic there would leave a ghost icon | |
| 11 | **Global hotkey** | Press `Ctrl+Shift+Space` twice from another app, then repeat with a panel open and with click-through enabled | One press hides every PanBan window. The next restores only the clickable watchlist without stealing focus | `RegisterHotKey` on a `HWND_MESSAGE` window owned by its own thread; `WM_HOTKEY` is dispatched there and only enqueues a `PlatformEvent` | |
| 12 | Hotkey conflict | Start another app that owns `Ctrl+Shift+Space`, then PanBan | PanBan starts; settings shows the shortcut error | `HotkeyError::Rejected` is surfaced through `hotkey_error` | |
| 13 | Drag the window | Drag the title area | The window follows the cursor | GPUI owns the drag (`app_owns_titlebar_drag`); `platform` adds no native loop | |
| 14 | Resize and density | Drag an edge; toggle compact mode with default and custom heights | The window resizes and is remembered; default density switches show two complete rows and custom heights survive | GPUI + atomic `desktop.json`; default-height tracking follows the active profile | |
| 15 | DPI 100% / 150% | Move the window between monitors with different scaling | Text and hit targets stay consistent | GPUI handles scaling; the frame is stored in logical points | |
| 16 | Launch at login | Enable it, sign out and back in | PanBan starts | Writes `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\\PanBan` | |
| 17 | Launch-at-login truth | Delete the Run value by hand, restart the app | The switch reads off | The registry is the source of truth and is reconciled on startup | |
| 18 | Update check | Settings → 关于 → 检查更新 | "已是最新" or an available version | The check is network-only and platform-neutral | |
| 19 | Update install | From an older build: Settings → 关于 → 检查更新 → 下载并更新 → 重启并更新 | The app downloads, verifies, installs and starts the new build without a browser or elevation | Inno Setup uses `/SILENT`, `/NORESTART`, the current `/DIR` and the existing single-instance `AppMutex`; errors stay visible and `setup.log` is in the staging directory | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-27; 0.9.0 → 0.9.1 debug fixture with a signed local manifest and setup version validation |
| 20 | Data and logs | After a run, look at the paths | `%APPDATA%\\PanBan\\panban.sqlite3`, `%APPDATA%\\PanBan\\desktop.json`, `%LOCALAPPDATA%\\PanBan\\logs\\panban.log` | | |
| 21 | Watchlist survives an update | Install a newer build over the old one | Rows and settings are intact | The data lives outside the install directory | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-27; 0.9.0 → 0.9.1 debug fixture, custom profile, identical item and revision 1 |
| 22 | No console flash | Launch from Explorer (release build) | No console window appears | `windows_subsystem = "windows"` on release builds only | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-20; debug fixture switched to the Windows GUI subsystem |
| 23 | Offline start | Disable the network, start PanBan | The window opens, the top status reports the failure honestly | Providers fail into `MarketError`; the UI shows a state instead of a blank | |
| 24 | **Named-pipe IPC** | Run `panban list --json`, then `panban daemon status --json` | The first command auto-starts one daemon; status reports one running instance | Profile lock is held for the daemon lifetime; pipe ACL and path need real Windows validation | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-19 |
| 25 | Shared daemon state | Keep Desktop and `quote --watch` open, then add/remove/reorder from another CLI | Both interfaces receive the same snapshot; no row is lost | Client subscriptions and revision CAS | |
| 26 | Manual daemon stop | Run `daemon stop`, then `daemon status` | Status reports unavailable without starting anything; clients do not immediately restart it | The profile stop marker suppresses auto-start | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-19 |
| 27 | **Update with running helper** | Keep daemon running, install a newer Desktop over it | Accepted writes drain, helper is replaced, the new Desktop restores daemon and watchlist | Running `panban.exe` cannot be overwritten; the stop marker prevents a mid-install auto-start | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-27; a second watch blocked the update and the stop marker rolled back, then install/restart succeeded after it exited with a new daemon and setup payload cleanup |
| 28 | **Daemon crash recovery** | Keep Desktop and `quote --watch` open, then force-stop the daemon | Both reconnect to one new instance; watch emits a restored snapshot; stopping watch leaves only Desktop subscribed | Reconnect, profile lock and subscription cleanup are exercised together | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-19 |
| 29 | **CLI PATH registration** | Settings → 关于 → 命令行工具, install and remove the CLI (previous result predates the tab change) | The current Desktop directory is prepended once and removed without changing other user PATH entries | Registry type is preserved; `%VAR%` entries are expanded for comparison; environment changes are broadcast | pass, Windows 11 26300.9974 (x64 on Arm64), 2026-12-20; Ctrl+, opened Settings, a new terminal ran `panban --version` and `capabilities --json`; duplicate removal preserved REG_EXPAND_SZ and other entries |
| 30 | **Native-style settings** | Press `Ctrl+1` through `Ctrl+4`, including rapid repeated changes, then manually shrink Settings | The 400×320 settings toolbar selects 通用, 外观, 行情 and 关于 in that order. Switching keeps the frame fixed. Content stays scrollable after manual shrinking | GPUI owns resizing. Each tab resets the shared scroll handle on selection | |
| 31 | **Search and undo** | Open Search with `Ctrl+K`; add a stock, confirm an existing stock, remove one and undo | Search opens beside Main at 320×272 and keeps a fixed frame while results scroll; Enter adds or opens without toggling removal; undo restores the original position through the daemon | Window activation dismisses Search on outside clicks; restore is a separate typed daemon operation | |
| 32 | **Auxiliary dismissal** | Use Esc and `Ctrl+W` in Search, Detail and Settings | Only the current panel closes; another open PanBan window receives focus | Explicit close defers teardown and refocuses; outside-click dismissal does not steal focus | |
| 33 | **Local data reset** | Add a stock and change a Desktop setting, then confirm 设置 → 通用 → 重置本地数据; repeat with `panban reset --yes` | daemon stops, database and Desktop config are removed, logs remain, and the next launch opens an empty current-schema profile | Stop marker and profile lock block auto-start during deletion; reset must also work with an unreadable old schema | |

## Update installation

Windows stages the verified per-user installer and invokes it when the user
chooses “重启并更新”. Staging checks the setup product and version resource
against the signed manifest. A temporary hidden `cmd` script waits for the old
PID before starting Setup, so the mutex does not interrupt the normal update
with a “close and click OK” prompt. `CloseApplications=yes` and the existing
`Local\PanBanSingleInstance` mutex remain the final protection.
`RestartApplications=no` deliberately avoids a dependency on
`RegisterApplicationRestart`; the `[Run]` entry with `skipifnotsilent` starts the
new build after a successful silent install. Before the handoff, Desktop writes
the stop marker even when the helper is already absent, then drains and stops a
running helper. A failed handoff restores the prior daemon state; a failed setup
relaunches the old Desktop, whose startup clears that marker. The fixed staging
directory is reused, and setup deletes its installer payload on both success
and failure while retaining the small log and command script.

Rows 19, 21 and 27 were rerun on Windows 11 build 26300.9974 on 2026-12-27
for the two-phase transaction, PowerShell setup validation and fixed staging
cleanup. A compile check is not an update test; rerun the same rows for later
installer, staging or relaunch changes.

The installer now saves the HKCU Run value before an upgrade and restores it
after the old uninstaller removes it, together with the CLI PATH registration
work. Rows 16, 17, 19, 21, 27 and 29 predate that change and must be rerun on
real Windows hardware before the next release; the current README labels
Windows as Preview until they pass.

The update transaction also now copies the previous `PanBanDesktop.exe` and
`panban.exe` to `%TEMP%\panban-update\previous` before running setup and
restores them if setup fails. That change is compile-checked only so far;
rows 19, 21 and 27 must be rerun on real Windows hardware before release.

## Re-running it

Add the Windows build number and the date to the row you re-tested, and commit
the table with the change that prompted the run:

```
| 5 | Whole-window opacity | ... | ... | ... | pass, Win 11 <build>, YYYY-MM-DD |
```
