# uTalk

无需服务器的局域网聊天软件，支持 Windows 和 macOS，能和内网通、飞鸽互通。

当前版本 1.10.0，各版本变化见 [更新记录](CHANGELOG.md)。

## 功能

- **单聊与群聊**：文字、图片、文件和文件夹，大文件断点续传；uTalk 群、内网通原生群和群发。
- **内网通互通**：与内网通 3.4.3055 互发文字、图文、文件和文件夹；支持撤回、振屏、密聊、离线消息和离线文件，可编辑对外公开的个人名片。
- **飞鸽互通**：兼容 IPMsg 协议的客户端，经 UDP/TCP 2425 收发文字和文件。
- **uTalk 之间加密**：单聊经 Noise 加密通道传输，可核对设备指纹。
- **离线待发**：对方不在线时，文字和附件先排队，上线后自动发出。
- **本地加密保存**：聊天记录用 SQLCipher 加密，密钥由 Windows 数据保护或 macOS 钥匙串保管；支持应用锁。
- **MCP**：本机 AI 助手经授权后可以查询聊天记录、发送消息。
- **命令行**：`utalk-cli` 用于定向探测、收发文字和附件验证。

## 系统要求

- Windows 10/11 x64，需要 WebView2（安装包可内置）。
- macOS 11 及以上。Release 提供 Apple 芯片专用的 arm64 版和同时支持 Intel 的通用版；发布脚本默认构建本机架构，加 `--universal` 构建通用版。

## 构建

需要 Rust（edition 2024）、Node.js 24 和 pnpm 10。Windows 另需 Visual Studio C++ 生成工具和 Strawberry Perl，macOS 另需 Xcode 命令行工具。

```sh
pnpm install --frozen-lockfile
pnpm desktop                      # 开发运行
scripts/release-macos.sh          # macOS：生成 DMG
```

```powershell
. .\scripts\env.ps1
.\scripts\release.ps1 -Installer  # Windows：生成安装包和便携 ZIP
```

产物在 `releases/`。未配置签名时，macOS 版为临时签名，首次打开需在「系统设置 → 隐私与安全性」中确认。完整的环境配置、测试和发布说明见 [开发与测试](docs/development.md)。

## 网络与端口

| 用途 | 端口 |
| --- | --- |
| 内网通发现与名片、文字 | UDP 9011、9012 |
| 内网通文件 | 对方名片公布的动态 TCP 端口 |
| 飞鸽互通、uTalk 加密单聊 | UDP/TCP 2425 |

启动后自动上线并在局域网广播。macOS 首次运行会询问本地网络权限。原生内网通和飞鸽通道不加密，请在可信网络中使用。端口冲突、定向地址等设置见 [使用说明](docs/guide.md#网络与连接)。

## 文档

- [使用说明](docs/guide.md)：各项功能的用法和限制
- [功能清单](FEATURES.md)：能力、限制与测试依据
- [内网通互通记录](docs/compatibility.md)：协议分析与实测结果
- [架构与维护指南](docs/architecture.md)
- [路线图](ROADMAP.md)

## 说明

uTalk 与内网通、飞鸽的开发者没有关联。互通基于协议分析，仅为兼容目的；uTalk 不附带这些软件的程序、表情图片或其他资源。
