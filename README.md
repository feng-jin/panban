# 盘伴 PanBan

**给 A 股上班族的桌面悬浮盯盘工具。**

上班摸鱼想瞄一眼自选股，又不想让行情软件占满屏幕？盘伴把自选股放进一个常驻桌面角落的小窗口：无边框、可置顶、可半透明、可点击穿透。红涨绿跌一眼扫到；需要细看时再打开分时和日 K，看完收起，不打断手头的事。

[![版本](https://img.shields.io/github/v/release/feng-jin/panban)](https://github.com/feng-jin/panban/releases/latest)
![平台](https://img.shields.io/badge/macOS%2013%2B%20%7C%20Windows%2010%2F11-6e6e73)

## 为什么用盘伴

- **不抢屏**：一个小窗贴在屏幕角落，默认两行、更多自选在窗内滚动。
- **不打扰**：可半透明、可点击穿透、可随时隐藏；开启穿透后鼠标直接落到下层应用，按快捷键就能唤回。
- **不上传**：不需要账号，自选和设置只存在本机。
- **够用就好**：搜索、自选、分时、日 K。不连券商，不下单，不荐股。

## 安装

### 下载

从 [GitHub 发布页](https://github.com/feng-jin/panban/releases/latest) 下载对应版本：

| 系统 | 文件 |
| --- | --- |
| macOS（Apple Silicon） | `PanBan-macos-arm64.zip` |
| macOS（Intel） | `PanBan-macos-x64.zip` |
| Windows 10 / 11（64 位） | `PanBan-<version>-setup.exe` |

macOS 解压后把 `PanBan.app` 拖进「应用程序」。Windows 双击安装包即可，按当前用户安装，不需要管理员权限。

### CLI 与 Desktop 联动

macOS 直接安装预编译终端程序，无需 Rust：

```bash
curl -fsSL https://github.com/feng-jin/panban/releases/latest/download/install.sh | sh
```

Windows 使用发布页中的 `panban-cli-windows-x64.zip`，或在 PowerShell 执行：

```powershell
irm https://github.com/feng-jin/panban/releases/latest/download/install.ps1 | iex
```

安装器会验证发布签名和二进制 SHA-256。默认安装到用户目录，不要求管理员权限；CLI 与 Desktop 通过同一个本地 daemon 共享自选股和行情。

已安装 Desktop 时，也可以在「设置 → 命令行」中安装或移除 `panban`。它使用 Desktop 内置的同一版本，随 Desktop 一起更新。

```bash
panban list
panban quote 600519 300750
panban search 茅台
panban kline 600519 --days 240
panban --help
```

查询加 `--json` 可供脚本或 Agent 使用；`panban quote 600519 --watch --jsonl` 持续输出行情快照。Agent 使用说明见 [skills/panban/SKILL.md](skills/panban/SKILL.md)。

### 首次打开

macOS 没有做 Apple 公证，Windows 安装包也没有代码签名，系统会先拦一下：

- **macOS**：右键点 `PanBan.app` 选「打开」，或到「系统设置 → 隐私与安全性」点「仍要打开」。
- **Windows**：SmartScreen 提示时点「更多信息」→「仍要运行」。

### 系统要求

- macOS 13 Ventura 或更高（Apple Silicon / Intel）
- Windows 10 / 11（64 位）

## 功能

### 悬浮窗

- 无边框、圆角、毛玻璃；拖标题栏移动，拖边缘调整宽高，大小会被记住。
- 始终置顶、整窗不透明度（50%–100%）、点击穿透、锁定位置、紧凑悬浮窗，都在设置里单独开关。
- 位置、大小和大部分设置自动保存，下次启动原样恢复。**点击穿透出于安全考虑不会保留**，重启后自动关闭。
- 隐藏只是收起，不退出；菜单栏图标和全局快捷键随时唤回。

### 自选股

- 按名称或代码搜索（「茅台」「600519」都行），回车添加第一条结果，也可以直接点。
- A 股习惯配色：红涨、绿跌、平盘灰。
- 拖拽排序带抬起预览、插入线和边缘自动滚动；右键菜单可以上移、下移、独立窗口查看或删除。
- 列表为空会显示添加引导；点击某一行选中并打开详情窗。

### 详情窗

- 「分时」和「日 K」两个页签，十字光标跟随鼠标，图表可拖动平移、滚轮缩放。
- 独立的不透明度滑块，可以和主窗分开调。

### 菜单栏与快捷键

菜单栏（macOS）或通知区域（Windows）常驻图标，第一行显示「N 只 · 行情状态」。菜单里可以显示/隐藏悬浮窗、切换置顶与穿透、打开设置、检查更新、退出。macOS 应用菜单也提供「设置…」（`⌘,`）和「退出盘伴」（`⌘Q`）。

| 操作 | macOS | Windows |
| --- | --- | --- |
| 唤回窗口 / 恢复交互 | `⌥⇧Space` | `Ctrl+Shift+Space` |
| 关闭搜索或菜单、取消拖拽；再按一次隐藏窗口 | `Esc` | `Esc` |
| 隐藏窗口 | `⌘W` | `Ctrl+W` |

快捷键固定，暂不支持自定义；被其他应用占用时设置里会提示。开机自动启动在设置里打开。

### 行情

默认每 3 秒刷新，可改成 5、10、30 秒。只在交易时段轮询：开盘、午休、收盘各刷新一次，夜间和周末不发请求。窗口隐藏或连续失败时自动放慢。窗口底部显示当前状态：

| 状态 | 含义 |
| --- | --- |
| 行情正常 | 最近一次刷新正常 |
| 行情延迟 | 刷新开始变慢，可能是网络较慢 |
| 数据陈旧 | 多个周期都没刷新成功，建议检查网络或切数据源 |
| 已断开 | 连续刷新失败，界面保留上一次的数据 |
| 待开盘 / 集合竞价 / 午间休市 / 收盘竞价 / 已收盘 / 盘后交易 / 周末休市 | 非连续竞价时段：显示当前阶段，价格是最近一次的 |

交易时间按周一至周五判断：9:15–9:25 开盘集合竞价、9:30–11:30 与 13:00–14:57 连续竞价、14:57–15:00 收盘集合竞价、15:05–15:30 盘后固定价格交易（2026 年 7 月起覆盖全部 A 股，按收盘价成交）。节假日不单独识别。数据源可在设置里切换：

| 数据源 | 特点 | 注意 |
| --- | --- | --- |
| 新浪财经（默认） | 日常看价、分时、日 K | 不复权；日 K 没有成交额；分时第一根是 09:31 |
| 东方财富 | 前复权日 K、成交额 | 部分接口对网络敏感，可能刷新失败 |

想看复权日 K 和成交额就切到东方财富；切换后一直失败，换回新浪即可。

### 本地数据

| 内容 | macOS | Windows |
| --- | --- | --- |
| 共享数据 | `~/Library/Application Support/PanBan/panban.sqlite3` | `%APPDATA%\PanBan\panban.sqlite3` |
| Desktop 配置 | `~/Library/Application Support/PanBan/desktop.json` | `%APPDATA%\PanBan\desktop.json` |
| 日志 | `~/Library/Logs/PanBan/panban.log` | `%LOCALAPPDATA%\PanBan\logs` |

自选股、共享设置和行情缓存由本地 daemon 写入 SQLite；窗口位置、透明度和 Desktop 布局使用独立配置文件，原子写入。想彻底重置，退出客户端和 daemon 后删除这两个数据文件即可。卸载：macOS 把 `PanBan.app` 移到废纸篓，Windows 在「设置 → 应用」里卸载。

### 更新

macOS 和 Windows 都可以在设置底部检查并在应用内完成更新：下载验签后按提示重启。Windows 复用原安装程序静默覆盖当前安装目录，不需要管理员权限。数据存在应用之外，更新不会丢自选和设置。

## 反馈与许可

遇到问题或有建议，欢迎到 [GitHub Issues](https://github.com/feng-jin/panban/issues) 反馈；附上系统版本、盘伴版本和日志会更容易定位。日志在 macOS 的 `~/Library/Logs/PanBan/`、Windows 的 `%LOCALAPPDATA%\PanBan\logs\`，超过 5 MB 自动轮转，最多占两份。

[MIT](LICENSE) 许可。盘伴只用于个人查看行情，不构成投资建议；行情来自第三方公开接口，可能存在延迟、缺失或错误，实际交易请以券商为准，并遵守数据提供方的使用条款。

想改代码？先读 [AGENTS.md](AGENTS.md)（约束与命令），结构见 [docs/architecture.md](docs/architecture.md)。
