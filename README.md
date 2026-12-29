<div align="center">
  <img src="assets/icon.png" alt="盘伴图标" width="88">
  <h1>盘伴 PanBan</h1>
  <p><strong>把 A 股自选股放进桌面角落。</strong></p>
  <p>轻量悬浮盯盘：置顶、半透明、点击穿透，想看就看，不打断手头的工作。</p>
  <p>
    <a href="https://github.com/feng-jin/panban/releases/latest"><img src="https://img.shields.io/github/v/release/feng-jin/panban" alt="最新版本"></a>
    <img src="https://img.shields.io/badge/macOS%2013%2B%20%7C%20Windows%20Preview-6e6e73" alt="运行平台">
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT 许可"></a>
  </p>
  <p><a href="https://github.com/feng-jin/panban/releases/latest"><strong>下载最新版</strong></a> · <a href="#快速上手">快速上手</a> · <a href="https://github.com/feng-jin/panban/issues">问题反馈</a></p>
</div>

<p align="center">
  <img src="docs/images/detail-kline.png" alt="盘伴的日 K 详情窗口" width="720">
  <br>
  <sub>截图使用内置模拟行情，仅用于展示界面。</sub>
</p>

## 核心功能

- **悬浮盯盘**：小窗常驻桌面角落，红涨绿跌一眼可见；支持置顶、透明度调节和鼠标点击穿透。
- **分时与日 K**：点击股票即可展开详情，支持十字光标、拖动平移和滚轮缩放。
- **自选管理**：按名称、代码或拼音搜索，拖动排序，右键快速移除；覆盖沪深北 A 股和常见指数。
- **简单且私密**：无需账号，自选股与设置保存在本机；亮暗主题随系统切换。

<p align="center">
  <img src="docs/images/watchlist.png" alt="盘伴的悬浮自选窗口" width="380">
</p>

## 下载安装

从 [GitHub 发布页](https://github.com/feng-jin/panban/releases/latest) 下载对应版本：

| 系统 | 下载文件 | 安装方式 |
| --- | --- | --- |
| macOS 13+（Apple Silicon） | `PanBan-macos-arm64.zip` | 解压后将 `PanBan.app` 拖入「应用程序」 |
| macOS 13+（Intel） | `PanBan-macos-x64.zip` | 同上 |
| Windows 10 / 11（64 位，Preview） | `PanBan-<version>-setup.exe` | 双击安装，无需管理员权限 |

首次打开时，macOS 13/14 可右键应用选择「打开」，macOS 15 及以上需在「系统设置 → 隐私与安全性」中点击「仍要打开」；Windows 可在 SmartScreen 提示中选择「更多信息」→「仍要运行」。当前发布包尚未完成 Apple Developer ID 签名与公证，Windows 安装包也尚未做 Authenticode 签名。Windows 版为 Preview，部分核心交互仍在真机验证，详见[验证记录](docs/windows-validation.md)。

## 快速上手

1. **添加自选**：点击 `＋`，或按 `⌘K` / `Ctrl+K`，搜索后按回车添加。
2. **查看详情**：点击股票打开分时或日 K；拖动股票调整顺序，右键可移除。
3. **调整与收起**：标题栏右侧的齿轮、托盘菜单或 `⌘,` / `Ctrl+,` 打开设置；按 `⌥⇧Space` / `Ctrl+Shift+Space` 隐藏或恢复悬浮窗。

<details>
<summary><strong>可选：在终端中使用 panban</strong></summary>

已安装 Desktop 时，可在「设置 → 关于 → 命令行工具」中安装 `panban`。CLI 与 Desktop 共享本地自选股和行情，也支持 JSON 输出，方便脚本与 Agent 使用。

```bash
panban list
panban quote 600519 300750
panban search 茅台
panban kline 600519 --days 240
panban --help
```

独立安装包也可在发布页下载；Agent 与脚本使用说明见[命令行指南](skills/panban/SKILL.md)。

</details>

## 行情与隐私

支持新浪财经和东方财富，可在设置中切换，搜索也使用所选数据源（命令行可用 `--source` 临时覆盖）。默认每 3 秒刷新；非交易时段不按该频率轮询，首次启动或新增自选会补取一次最新数据，工作日节假日根据行情时间戳自动识别为休市。查询行情时仅向所选数据源发送相关股票代码，搜索时发送搜索词。

盘伴不连接券商、不提供交易功能。行情来自第三方公开接口，可能存在延迟或错误，请以券商数据为准；本项目不构成投资建议。

## 本地数据与重置

自选股、设置和行情缓存只保存在本机。当前数据库 schema 为 4。schema 3 升级到 4 时会先在同目录保存 `panban.sqlite3.v3.bak`，再自动迁移自选股、共享设置（数据源和刷新周期）及修订号；旧行情缓存和 SQLite 内的窗口状态会被丢弃（窗口状态现在保存在 `desktop.json`）。更旧或更高的 schema 仍不兼容，原文件保持不变，需要重置；daemon 会在本地记录具体原因，并在窗口里显示出来。

需要清空时，在「设置 → 通用 → 重置本地数据」确认，或运行 `panban reset --yes`。重置会停止 daemon，删除当前 profile 的自选股、共享设置、行情缓存、schema 迁移备份和 Desktop 配置；日志会保留。Desktop 完成重置后退出，下次打开时使用空的当前 schema。

排查问题时，Desktop 日志位于 `~/Library/Logs/PanBan/panban.log`（macOS）或 `%LOCALAPPDATA%\PanBan\logs\panban.log`（Windows）；daemon 日志和最近一次启动失败记录位于 profile 根目录的 `daemon.log` / `daemon.error`（默认 profile 为 `~/Library/Application Support/PanBan` 或 `%APPDATA%\PanBan`）。

## 反馈与许可

欢迎通过 [GitHub Issues](https://github.com/feng-jin/panban/issues) 反馈问题或建议。项目采用 [MIT](LICENSE) 许可。

参与开发请阅读 [AGENTS.md](AGENTS.md) 与[架构说明](docs/architecture.md)。
