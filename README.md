# uTalk 0.2.0

Windows 优先的无服务器局域网单聊原型。使用 Tauri 2、Rust、Tokio、React、TypeScript、Vite、Tailwind CSS、shadcn/ui、Zustand、SQLx 与 SQLite。内网通兼容性和互通验证见 [测试记录](docs/compatibility.md)。

## 试用

1. 打开解压目录中的 `uTalk.exe`。运行需要 WebView2。启动时不发广播。
2. 点击「本机测试」后向「回声助手」发送文字。两个独立 UDP 套接字在 127.0.0.1 的临时端口上互通，不占用 2425。可以检查「已送达」和实际回显的文字。
3. 在「设置」里断开本机测试。在「设置」中修改昵称后点「开始发现」，就会使用 UDP 2425 在当前局域网广播。另一台设备应开启内网通或 uTalk 并允许对应的 UDP 流量。也可以用命令行指定单个设备。
4. 通过昵称、主机名、分组或 IP 查找联系人，选择后输入文字。Enter 发送，Shift + Enter 换行。「连接日志」最多保留 100 条事件，不含正文。

**端口冲突** 同一台电脑上的内网通、uTalk 命令行和桌面端可能争用 UDP 2425。不会强制退出已有程序。可选择「本机测试」，或将一个客户端放在另一台电脑或具有独立 IP 的虚拟机中。若多个网卡、VPN 或 VLAN 阻止广播，先用单一对端地址验证。

**使用边界** 本版只有明文消息和未认证的协议回执，适合可信测试网络。「已送达」表示收到对应地址与报文号的 ACK。未确认的消息也可能已送达。对端可能保存记录。文件、群聊、飞秋适配和加密均未启用。

## 会话和历史记录

- 「联系人」列出在线设备。「会话」按最后一条消息的写入顺序排列，显示时间、内容摘要及未读数。离线也能从「会话」查看历史。左侧搜索可查昵称、分组、主机、IP 和最近会话摘要。
- 在聊天窗口点击右上角的放大镜可按正文查找当前会话。每次加载最近 50 条，向上滚动后点击「加载更早消息」继续。中文、百分号和下划线按字面匹配，英文 ASCII 忽略大小写。
- 新消息在窗口有焦点、会话可见且已滚动到底部时标记为已读。此标记只影响本机。未确认的发送在断开或重启后仍显示为「未确认」，不会自动重发。
- Windows 桌面版将聊天记录、联系人快照和回执保存在 `%LOCALAPPDATA%\local.utalk.desktop\history.sqlite3`，数据库未加密。断开或退出不会清除历史。程序退出后再备份数据库。命令行不记录历史。
- 本机测试使用独立的固定会话，重连换端口也会保留。局域网按地址、登录名、主机名区分会话，地址变化可能生成新会话。旧版 v0.1 的内存消息无法自动恢复。

## 开发

使用近期稳定版 Rust（edition 2024）、Node.js 24 和 pnpm 10。Windows 需要 Visual Studio C++ 生成工具、Windows SDK 和 WebView2。提交的锁文件固定了前端和 Rust 依赖。

```powershell
# 在仓库根目录执行。若本机使用项目内的 .local Rust 工具链，此脚本只配置当前会话。
. .\scripts\env.ps1
pnpm install --frozen-lockfile
pnpm desktop
```

单独执行 `pnpm dev` 仅预览界面，浏览器不提供 UDP 通信。若使用系统 Rust，可直接运行 Cargo 和 pnpm。

```powershell
. .\scripts\env.ps1
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
pnpm build
cargo build -p utalk-cli --release --locked
pnpm tauri build --no-bundle
```

也可从项目根目录运行 `.\scripts\release.ps1`，在 `releases` 下生成带版本号的 Windows x64 目录和 ZIP 压缩包。压缩包需要目标电脑已有 WebView2。以上手动构建生成的可执行文件位于 `target/release`。需要 Windows 安装包时可运行 `pnpm tauri build`，配置为打包 NSIS 和 WebView2 离线安装程序，首次构建需要联网获取安装工具。

## 命令行

以下命令从解压目录执行。下面的示例地址须替换成获准测试的对端地址。省略 `--peer` 时会向 255.255.255.255:2425 广播上下线。指定 `--peer` 后仅向该地址主动发送发现和下线包，监听端仍会响应收到的正常协议报文。

```powershell
.\utalk-cli.exe --help
.\utalk-cli.exe --peer 192.0.2.10:2425 --probe
.\utalk-cli.exe --peer 192.0.2.10:2425 --send "你好，内网通"
.\utalk-cli.exe --name 测试端
```

交互命令包括 `/refresh`、`/send 192.0.2.10:2425 你好`、`/quit`。单次验证默认等待 6 秒，可用 `--wait` 调整。超时或失败返回非零退出码。命令行会打印收到的消息正文，请留意终端历史。

仅用本机两个终端也能验证。先在 A 运行第一行，再到 B 运行第二行。A 收到 B 的上线包后可以直接回复。

```powershell
.\utalk-cli.exe --bind 127.0.0.1:32425 --peer 127.0.0.1:32426 --name 甲
.\utalk-cli.exe --bind 127.0.0.1:32426 --peer 127.0.0.1:32425 --name 乙
```

## 代码结构

| 路径 | 职责 |
| --- | --- |
| `crates/utalk-protocol` | `Codec`、`Packet`、IPMsg 编解码和内网通版本处理 |
| `crates/utalk-core` | UDP 接收、发现、回复、去重、重试、联系人和事件 |
| `crates/utalk-storage` | SQLite 事务、回执匹配、未读进度、分页和检索 |
| `crates/utalk-cli` | 定向探测、交互收发和 ACK 退出码 |
| `src-tauri` | 桌面生命周期、命令、事件和本机回声助手 |
| `src` | React 组件、Zustand 会话状态和样式 |

可通过 `start_with` 注入实现 `Codec` 的编解码器，复用 UDP 引擎和桌面事件。当前版本使用一个 IPMsg 兼容编解码器处理两种版本标记。新协议若需要独立传输通道或认证流程，需另外实现相应传输与会话逻辑。
