# 盘伴 PanBan

**给 A 股上班族的桌面悬浮盯盘工具。**

上班摸鱼想瞄一眼自选股，又不想让行情软件占满屏幕？盘伴把自选股放进一个常驻桌面角落的小窗口：无边框、可置顶、可半透明、可点击穿透。红涨绿跌一眼扫到；需要细看时再打开分时和日 K，看完收起，不打断手头的事。

[![版本](https://img.shields.io/github/v/release/feng-jin/panban)](https://github.com/feng-jin/panban/releases/latest)
![平台](https://img.shields.io/badge/macOS%2013%2B%20%7C%20Windows%2010%2F11-6e6e73)

## 为什么用盘伴

- **不抢屏**：一个小窗贴在屏幕角落，默认两行、更多自选在窗内滚动。
- **不打扰**：可半透明、可点击穿透、可随时隐藏；穿透时鼠标落到下层应用，托盘可恢复交互。
- **本地保存**：不需要账号，自选和设置只存在本机；查询行情时只向所选数据源发送相关股票代码或搜索词。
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

已安装 Desktop 时，也可以在「设置 → 关于 → 命令行工具」中安装或移除 `panban`。它使用 Desktop 内置的同一版本，随 Desktop 一起更新。

```bash
panban list
panban quote 600519 300750
panban search 茅台
panban kline 600519 --days 240
panban --help
```

查询加 `--json` 可供脚本或 Agent 使用；所有数据命令的 `--json` 成功响应统一为
`{"output_version":3,"data":...}`。`panban quote 600519 --watch --jsonl`
持续输出行情快照。Agent 使用说明见 [skills/panban/SKILL.md](skills/panban/SKILL.md)，
装好 CLI 后也可以直接运行 `panban skill` 读取同一份说明。

### 首次打开

macOS 没有做 Apple 公证，Windows 安装包也没有代码签名，系统会先拦一下：

- **macOS**：右键点 `PanBan.app` 选「打开」，或到「系统设置 → 隐私与安全性」点「仍要打开」。
- **Windows**：SmartScreen 提示时点「更多信息」→「仍要运行」。

### 系统要求

- macOS 13 Ventura 或更高（Apple Silicon / Intel）
- Windows 10 / 11（64 位）。更新、安装、daemon/CLI 等 8 项已有真机记录；整窗透明度、点击穿透、托盘/快捷键等仍待逐项复测，明细见 [Windows 验证表](docs/windows-validation.md)。

## 功能

### 悬浮窗

- 默认横排单行，192 × 76 pt 显示两只股票。外观页可切换到 150 × 96 pt 的窄窗双行，额外显示股票代码。已有用户保留原布局和窗口尺寸。
- 报价数字固定对齐。低调配色仅标记涨跌幅，标准配色同时标记价格，极简配色只用正负号区分方向。亮暗随系统切换。
- 拖顶部手柄移动，拖边缘调整宽高。置顶、锁定位置和鼠标穿透在通用页设置。穿透在重启或重新唤出时关闭。
- 收起会立即隐藏主窗和所有辅助窗口，再按快捷键只恢复原位置的主窗。只想关闭穿透时，选择托盘里的「恢复交互」。

### 自选股

- 首次启动点「添加自选」。已有股票时可点顶部 `＋`，也可用 `⌘K` / `Ctrl+K` 或托盘打开搜索。
- 输入名称、代码或拼音，用 `↑` / `↓` 选择。点击整行或回车即可添加，搜索词会被选中，直接输入可继续添加。对已添加的股票执行同一操作可查看详情。
- 拖动股票可调整顺序。右键菜单提供查看详情、移到最前、上移、下移和移除自选。移除后可在顶部点「撤销」，有效期 6 秒。
- 主窗里用 `↑` / `↓` 切换行，`Enter` 打开或收起详情，`Option/Alt + ↑/↓` 调整顺序。

### 详情窗

- 在主窗旁打开，记住手动调整的尺寸。再点同一行、点外部或按 Esc 收起。切换股票保留「分时」/「日 K」页签和窗口位置。复权方式由所选数据源决定：东方财富为前复权，新浪为不复权。
- 十字光标跟随鼠标，拖动平移、滚轮缩放，双击或按 `0` 复位，`+` / `-` 键盘缩放；平移或缩放后顶部出现“回到最新”和复位按钮，回到最新时保留当前缩放宽度，复位后恢复简洁视图。
- 顶部显示最新行情，底部显示选中的历史时间点或完整 K 线日期。
- 独立的不透明度滑块，可以和主窗分开调。

### 设置

设置窗口默认 400 × 320 pt。顶部工具栏可切换「通用」「外观」「行情」「关于」四页，切换时窗口尺寸保持不变。外观页提供配色样例，更改会在主窗实时预览，主窗与详情窗可单独设置 50%–100% 不透明度。行情页可切换数据源和刷新频率。关于页提供应用更新、项目反馈和可展开的命令行工具设置。

### 菜单栏与快捷键

托盘菜单顶部显示自选数量和行情状态，第一项操作可收起全部窗口或显示悬浮窗。启用鼠标穿透后会出现「恢复交互」。托盘也可调整置顶、穿透和锁定，添加自选、打开设置、检查更新或退出。macOS 应用菜单提供添加自选、设置和退出操作。Windows 快捷键为设计映射，真机进度见 [Windows 验证表](docs/windows-validation.md)。

| 操作 | macOS | Windows |
| --- | --- | --- |
| 全部收起 / 仅显示可交互的悬浮窗 | `⌥⇧Space` | `Ctrl+Shift+Space` |
| 打开添加自选 | `⌘K` | `Ctrl+K` |
| 取消拖拽、关闭当前面板或收起主窗 | `Esc` | `Esc` |
| 关闭当前辅助面板；主窗上隐藏 | `⌘W` | `Ctrl+W` |
| 切换设置页签 | `⌘1`–`⌘4` | `Ctrl+1`–`Ctrl+4` |

全局快捷键固定，暂不支持自定义；被其他应用占用时设置里会提示。开机自动启动在「设置 → 通用」里打开。

### 行情

默认每 3 秒刷新，可改成 5、10、30 秒。只在交易时段轮询：开盘、午休、收盘各刷新一次，夜间和周末不发请求。窗口隐藏或连续失败时自动放慢。悬浮窗顶部按需显示状态；点击状态可查看数据源、最近更新时间并重试：

行情正常时左上角不显示状态，保持小窗干净；需要提示时显示以下状态：

| 状态 | 含义 |
| --- | --- |
| N 只延迟 | 行情未及时更新，保留最近价格并标记延迟 |
| 已断开 | 无法连接后台或连续刷新失败，最近的报价标记为旧价 |
| 自选加载失败 | 尚未成功读取列表，点击重试 |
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

macOS 和 Windows 都可以在「设置 → 关于」检查并在应用内完成更新：下载验签后先暂存，重启时停止 daemon，再替换应用并启动新版本。Windows 复用原安装程序静默覆盖当前安装目录，不需要管理员权限。数据存在应用之外，更新不会丢自选和设置。

## 反馈与许可

遇到问题或有建议，欢迎到 [GitHub Issues](https://github.com/feng-jin/panban/issues) 反馈；附上系统版本、盘伴版本和日志会更容易定位。日志在 macOS 的 `~/Library/Logs/PanBan/`、Windows 的 `%LOCALAPPDATA%\PanBan\logs\`，超过 5 MB 自动轮转，最多占两份。

[MIT](LICENSE) 许可。盘伴只用于个人查看行情，不构成投资建议；行情来自第三方公开接口，可能存在延迟、缺失或错误，实际交易请以券商为准，并遵守数据提供方的使用条款。

想改代码？先读 [AGENTS.md](AGENTS.md)（约束与命令），结构见 [docs/architecture.md](docs/architecture.md)。
