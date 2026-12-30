<div align="center">
  <img src="assets/icon.png" alt="盘伴图标" width="88">
  <h1>盘伴 PanBan</h1>
  <p><strong>把 A 股自选股放进桌面角落。</strong></p>
  <p>安静、轻量、可信赖的桌面悬浮盯盘：置顶、半透明、点击穿透，想看就看，不打断手头的工作。</p>
  <p>
    <a href="https://github.com/feng-jin/panban/releases/latest"><img src="https://img.shields.io/badge/preview-unsigned-orange" alt="未签名早期预览"></a>
    <img src="https://img.shields.io/badge/macOS%2013%2B%20%7C%20Windows%20Preview-6e6e73" alt="运行平台">
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT 许可"></a>
  </p>
  <p><a href="https://github.com/feng-jin/panban/releases/latest"><strong>查看预览版</strong></a> · <a href="#快速上手">快速上手</a> · <a href="https://github.com/feng-jin/panban/issues">问题反馈</a></p>
</div>

> [!IMPORTANT]
> 当前发布包是**未签名的早期预览版**：macOS 包尚未完成 Developer ID 签名与公证，Windows 安装包尚未完成 Authenticode 签名，Windows 部分核心交互仍在真机验证。系统首次打开时可能拦截，这是当前分发方式的已知限制。请只从本仓库的 GitHub Releases 获取发布包，并在了解这一限制后试用；Windows 的验证范围见[验证记录](docs/windows-validation.md)。

<p align="center">
  <img src="docs/images/watchlist.png" alt="盘伴的悬浮自选窗口" width="380">
  <br>
  <sub>截图使用内置模拟行情，仅用于展示界面。</sub>
</p>

## 核心功能

- **悬浮盯盘**：小窗常驻桌面角落，红涨绿跌一眼可见；支持置顶、透明度调节和鼠标点击穿透。没有声音提醒，也不做价格推送。
- **安静刷新**：行情正常时不额外显示状态；非交易时段不按盯盘频率轮询，窗口收起后自动降频。
- **自选管理**：按名称、代码或拼音搜索，拖动排序，右键快速移除；覆盖沪深北 A 股和常见指数。
- **本地且只读**：无需账号，自选股与设置保存在本机；不连接券商、不提供交易功能。亮暗主题跟随系统。

### 需要多看一眼时

点击股票打开分时或日 K，支持十字光标、拖动平移和滚轮缩放。详情窗口按需打开、不常驻桌面。

<p align="center">
  <img src="docs/images/detail-kline.png" alt="盘伴的日 K 详情窗口" width="640">
  <br>
  <sub>截图使用内置模拟行情，仅用于展示界面。</sub>
</p>

## 早期预览：下载与安装

当前只提供早期预览包，尚未完成系统签名与公证。下载文件来自 [GitHub Releases](https://github.com/feng-jin/panban/releases/latest)，以最新 Release 为准：

| 系统 | 下载文件 | 当前状态 |
| --- | --- | --- |
| macOS 13+（Apple Silicon） | `PanBan-macos-arm64.zip` | 早期预览，未签名、未公证 |
| macOS 13+（Intel） | `PanBan-macos-x64.zip` | 早期预览，未签名、未公证 |
| Windows 10 / 11（64 位） | `PanBan-<version>-setup.exe` | Preview，未做 Authenticode 签名；部分核心交互待真机验证 |

macOS 解压后将 `PanBan.app` 拖入「应用程序」；Windows 安装包为当前用户安装，无需管理员权限。

<details>
<summary><strong>预览版首次打开说明（仅用于自行评估）</strong></summary>

以下方式会绕过系统对未签名应用的首次打开检查，只应在你确认信任本仓库源码和构建产物、并接受相应风险时使用；不建议普通用户把它作为日常使用的唯一版本，也不要为此关闭系统级安全保护。

- macOS 13/14：右键 `PanBan.app`，选择「打开」，再确认一次。
- macOS 15 及以上：在「系统设置 → 隐私与安全性」中点击「仍要打开」。
- Windows：在 SmartScreen 提示中选择「更多信息」→「仍要运行」。

</details>

## 快速上手

1. **添加自选**：点击 `＋`，或按 `⌘K` / `Ctrl+K`，搜索后按回车添加。
2. **查看详情**：点击股票打开分时或日 K；拖动股票调整顺序，右键可移除。
3. **调整与收起**：标题栏右侧的齿轮、托盘菜单或 `⌘,` / `Ctrl+,` 打开设置；按 `⌥⇧Space` / `Ctrl+Shift+Space` 隐藏或恢复悬浮窗。

<details>
<summary><strong>可选扩展：在终端中使用 panban</strong></summary>

命令行是桌面端之外的可选扩展，不是运行盘伴桌面端的必要条件。已安装 Desktop 时，可在「设置 → 关于 → 命令行工具」中安装 `panban`。CLI 与 Desktop 共享本地自选股和行情，也支持 JSON 输出，方便脚本与 Agent 使用。

```bash
panban list
panban quote 600519 300750
panban search 茅台
panban kline 600519 --days 240
panban --help
```

独立安装包也可在发布页下载；Agent 与脚本使用说明见[命令行指南](skills/panban/SKILL.md)。

排查版本与连接问题时，可运行只读诊断 `panban doctor`（或 `panban doctor --json`）。它不会启动、升级、重启 daemon，也不会触发数据库迁移。

</details>

## 行情与数据边界

盘伴只读取公开行情，不连接券商，也不提供交易功能。行情来自新浪财经和东方财富的公开接口，没有可用性承诺，可能延迟、缺失或因接口变更而暂时不可用。请以券商数据为准；本项目不构成投资建议。

- **静默刷新**：默认每 3 秒刷新，只在交易时段按该频率轮询；非交易时段停止高频轮询，窗口收起后刷新间隔至少 15 秒。首次启动或新增自选会补取一次最新数据；工作日节假日根据行情时间戳自动识别为休市。
- **数据源差异**：两个数据源并不等价，切换后详情页采用的复权方式和可用字段会随之改变。页面会标明当前数据源和实际复权方式，搜索也使用所选数据源；命令行可用 `--source` 临时覆盖。

  | 数据源 | 日 K 口径 | 其他 |
  | --- | --- | --- |
  | 东方财富 | 前复权 | 有成交额，支持批量行情 |
  | 新浪财经 | 不复权 | 日 K 无成交额 |

- **异常可见**：行情延迟、陈旧、缺失或接口失败时，界面会保留最近可用数据并标明“延迟”“旧价”或“无报价”，不会把旧值显示成正常更新。
- **查询范围**：查询行情时仅向所选数据源发送相关股票代码，搜索时仅发送搜索词；自选股与设置保存在本机。

## 本地数据与恢复

自选股、设置和行情缓存只保存在本机。当前数据库 schema 为 4，从 schema 3 开始通过连续、单向的 Migration 升级。升级前会在同目录保存一次 `VACUUM INTO` 快照（例如 `panban.sqlite3.v3.bak`），随后在单个事务中逐级迁移；schema 3 升级到 4 时会保留自选股、共享设置（数据源和刷新周期）及修订号，旧行情缓存和 SQLite 内的窗口状态会被丢弃（窗口状态现在保存在 `desktop.json`）。

更高 schema 的数据库会被拒绝打开，并提示升级 PanBan；不支持的历史 schema 或无法读取的数据库会保留原文件与备份，并提示恢复路径。迁移失败会回滚事务、保留原文件和备份，错误中会给出备份位置。版本不兼容不会引导或自动重置数据；需要清空时，仍由用户显式在「设置 → 通用 → 重置本地数据」确认，或运行 `panban reset --yes`。重置会停止 daemon，删除当前 profile 的自选股、共享设置、行情缓存、schema 迁移备份和 Desktop 配置；日志会保留。

Desktop 和 CLI 可以运行不同软件版本，只要 IPC 协议一致；可选功能由 daemon 的 capabilities 判断。更新时旧程序会保留到新 daemon 成功打开数据库并返回首个快照之后；如果其他客户端仍在订阅，已暂存的更新包会保留以便稍后重试。完整规则见[版本与兼容性](docs/versioning.md)。

排查问题时，Desktop 日志位于 `~/Library/Logs/PanBan/panban.log`（macOS）或 `%LOCALAPPDATA%\PanBan\logs\panban.log`（Windows）；daemon 日志和最近一次启动失败记录位于 profile 根目录的 `daemon.log` / `daemon.error`（默认 profile 为 `~/Library/Application Support/PanBan` 或 `%APPDATA%\PanBan`）。

## 反馈与许可

欢迎通过 [GitHub Issues](https://github.com/feng-jin/panban/issues) 反馈问题或建议。项目采用 [MIT](LICENSE) 许可。

参与开发请阅读 [AGENTS.md](AGENTS.md) 与[架构说明](docs/architecture.md)。
