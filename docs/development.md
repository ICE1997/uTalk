# 开发与测试

## 开发

使用近期稳定版 Rust（edition 2024）、Node.js 24 和 pnpm 10。Windows 需要 Visual Studio C++ 生成工具、Windows SDK、WebView2 和 [Strawberry Perl](https://strawberryperl.com/)：聊天数据库使用的 SQLCipher 在 Windows 上依赖随构建编译并静态链接的 OpenSSL，其配置脚本需要 Windows 版 Perl（Git for Windows 自带的 MSYS perl 不适用）。把 Strawberry Perl 便携版解压到 `.local\perl` 后，`scripts\env.ps1` 会自动通过 `OPENSSL_SRC_PERL` 使用它，无需安装或改 PATH；也可自行设置 `OPENSSL_SRC_PERL`。macOS 版使用系统 CommonCrypto，无需 OpenSSL。macOS 需要 Xcode 命令行工具（`xcode-select --install`）。提交的锁文件固定了前端和 Rust 依赖。

```powershell
# Windows，在仓库根目录执行。若本机使用项目内的 .local Rust 工具链，此脚本只配置当前会话。
. .\scripts\env.ps1
pnpm install --frozen-lockfile
# 界面测试使用 Playwright 浏览器，Windows 默认用已安装的 Edge
npx playwright install chromium
# 开发环境需要 MCP 时先构建同目录桥接程序
cargo build -p utalk-mcp --locked
pnpm desktop
```

```sh
# macOS，在仓库根目录执行
pnpm install --frozen-lockfile
# 界面测试另在 WebKit 中运行，与 macOS 的 WKWebView 一致
npx playwright install chromium webkit
cargo build -p utalk-mcp --locked
pnpm desktop
```

单独执行 `pnpm dev` 仅预览界面，浏览器不提供 UDP 通信。若使用系统 Rust，可直接运行 Cargo 和 pnpm。

提交或发布前运行 `pnpm check`，它在 Windows 上调用 `scripts/check-all.ps1`（Windows PowerShell 5.1 或 PowerShell 7），在 macOS 和 Linux 上调用 `scripts/check-all.sh`。两者依次运行 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo test --workspace --locked`、`pnpm check:frontend`、`pnpm check:types`（生成的 IPC 类型是否最新）、`pnpm build` 和 `pnpm test:ui`，遇到第一个失败即停止。Windows 版另运行依赖边界检查 `scripts/check-architecture.ps1`，macOS 另以 `UTALK_BROWSER=webkit` 再跑一遍界面测试。仓库没有托管 CI，请在本机运行。

以下为单独的检查和专项测试（Windows PowerShell）：

```powershell
. .\scripts\env.ps1
cargo fmt --all -- --check
.\scripts\check-architecture.ps1
pnpm check:frontend
cargo test --workspace --locked
# 可选。用 Windows x64 发布构建对比在线设备查询与经典版群图片准备开销
.\scripts\test-performance.ps1 -Runs 5
# Windows 本机回环，反复重建两端会话、收发文字和文件并采样测试进程的内存和句柄。可指定 5 至 28800 秒
.\scripts\test-stability.ps1 -Seconds 60
# 仅运行原生编解码、传输和消息历史回归
.\scripts\test-native.ps1
# 可选。另在 WSL2 中运行固定端口的回环测试。请替换为已安装的发行版名称。
# 需安装 Rust 的 x86_64-unknown-linux-musl 目标，使用 WSL2 的 NAT 网络。
.\scripts\test-native.ps1 -WslDistribution Ubuntu-24.04
# 原生名片、群聊、双向文字和文件测试，需回环地址 UDP 9011、9012 及 UDP/TCP 2425 可用
cargo test -p utalk-core --lib directory_loopback -- --ignored --test-threads=1
cargo test -p utalk-core --locked folder -- --include-ignored --test-threads=1
# Windows 桌面及 WebView2 测试含原生端口冲突恢复，请确保回环地址 UDP 9011、9012 可用
cargo build -p utalk-mcp --locked
cargo test -p utalk --locked -- --ignored --skip real_codex --test-threads=1
# 可选，需要本机 codex.exe，使用独立的临时配置和两个本机回环端
cargo test -p utalk --locked real_codex -- --ignored --nocapture
# 对本机活动 IPv4 网卡逐个绑定临时 UDP 和 TCP 端口，不发送发现报文
cargo test --locked -p utalk-core --lib bind_system_adapters -- --ignored --nocapture
cargo clippy --workspace --all-targets --locked -- -D warnings
pnpm build
# 使用模拟桌面接口，Windows 默认启动无头 Edge，其他系统用 Playwright 的 Chromium。
# 可通过 UTALK_BROWSER 选择其他已安装的浏览器通道，UTALK_BROWSER=webkit 使用 WebKit。
pnpm test:ui
cargo build -p utalk-cli -p utalk-mcp --release --locked
pnpm tauri build --no-bundle
```

macOS 上的常用命令：

```sh
scripts/check-all.sh
pnpm test:ui
UTALK_BROWSER=webkit pnpm test:ui
cargo build -p utalk-mcp --locked
# 生成 uTalk.app 和 DMG。macOS 配置的 beforeBuildCommand 会构建并签名同版本 utalk-mcp，放进 Contents/MacOS
pnpm tauri build
```

也可从项目根目录运行 `.\scripts\release.ps1`，在 `releases` 下生成带版本号的 Windows x64 目录、ZIP 压缩包和 SHA-256 校验文件，目标电脑需有 WebView2。在 macOS 上运行 `scripts/release-macos.sh`（加 `--universal` 可同时支持 Apple 芯片和 Intel），生成包含 MCP 桥接程序的 DMG、命令行压缩包、SHA-256 校验文件和记录提交号的清单。设置 `APPLE_SIGNING_IDENTITY` 后由 Tauri 签名，脚本还会用 `spctl` 检查 Gatekeeper，因此正式签名版需同时配置 Tauri 的公证变量；否则为临时签名，首次打开需在「隐私与安全性」中确认。本机开发时可在登录钥匙串中放一个名为 “uTalk Local Signing” 的自签名代码签名证书：`pnpm app:mac`（只生成 uTalk.app）和发布脚本会自动用它签名，签名在每次构建之间保持不变，钥匙串和“本地网络”权限就不会在每次重新构建后再次询问；它不能用于公证分发。两个脚本都会核对 `package.json`、Rust 工作区和每个 `tauri*.conf.json` 的版本与窗口标题，工作区有未提交修改时拒绝构建，确需构建时加 `-AllowDirty`（Windows）或 `--allow-dirty`（macOS），清单会记录 `dirty`。原生会话和传输均由 Rust 实现，构建和运行均无需 Python。

应用内更新读取 `https://github.com/ICE1997/uTalk/releases/latest/download/latest.json`，下载的安装包须用更新密钥签名，公钥在 `src-tauri/tauri.conf.json` 的 `plugins.updater.pubkey`。设置 `TAURI_SIGNING_PRIVATE_KEY`（私钥内容或路径）和 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 后，两个发布脚本另外生成签名的 `*-setup.exe.sig`、`*.app.tar.gz` 与 `*.app.tar.gz.sig`；未设置时照常打包，只是不提供应用内更新。GitHub 的 Release 工作流从同名仓库 Secrets 读取这两个变量，并在草稿中附上 `latest.json`。macOS 包用 “uTalk Local Signing” 签名时，应用内更新后钥匙串不会再次询问：把该身份导出为 .p12，Base64 内容存为 Secret `MACOS_CERTIFICATE`，导出密码存为 `MACOS_CERTIFICATE_PASSWORD`；未设置时为临时签名。私钥丢失后已安装的版本无法再自动更新，只能手动安装一次带新公钥的版本，请离线备份私钥和密码。

手动构建生成的可执行文件位于 `target/release`，macOS 的 `pnpm tauri build` 产物位于 `target/release/bundle`。Windows 安装包请运行 `.\scripts\release.ps1 -Installer`：在便携包之外生成带 WebView2 离线安装程序的 NSIS 安装包，并把同版本 `utalk-mcp.exe` 装在 `uTalk.exe` 旁；加 `-RequireWebView2` 生成不带运行时的小安装包。首次构建需要联网获取安装工具。直接运行 `pnpm tauri build` 得到的 NSIS 安装包不含 MCP 桥接程序。

## 命令行

命令行默认沿用明文互通模式。仅在隔离测试环境，两端同时加上 `--secure-test --peer 对端IPv4:端口` 可要求加密通信。每次运行都会生成临时身份，不保存信任关系。此模式不接受明文对端，文字也需要 TCP。两端均启用该选项时，可在发送端使用 `--folder 测试目录`，接收端使用 `--receive-dir 接收目录`。仅在受控测试链路使用命令行自动接收。

以下命令从解压目录执行。省略 `--name` 时默认显示设备名称。下面的示例地址须替换成获准测试的对端地址。省略 `--peer` 时会向 255.255.255.255:2425 广播上下线。指定 `--peer` 后仅向该地址主动发送发现和下线包，监听端仍会响应收到的正常协议报文。

```powershell
.\utalk-cli.exe --help
.\utalk-cli.exe --peer 192.0.2.10:2425 --probe
.\utalk-cli.exe --peer 192.0.2.10:2425 --send "你好，内网通"
.\utalk-cli.exe --name 测试端
```

交互命令包括 `/refresh`、`/send 192.0.2.10:2425 你好`、`/quit`。文字、发现验证默认等待 6 秒，可用 `--wait` 调整。超时或失败返回非零退出码。命令行会打印收到的消息正文，请留意终端历史。

仅用本机两个终端也能验证。先在 A 运行第一行，再到 B 运行第二行。A 收到 B 的上线包后可以直接回复。

```powershell
.\utalk-cli.exe --bind 127.0.0.1:32425 --peer 127.0.0.1:32426 --name 甲
.\utalk-cli.exe --bind 127.0.0.1:32426 --peer 127.0.0.1:32425 --name 乙
```

### 定向附件验证

仅在可信环境中用单个对端测试。下方地址为示例，请替换为测试设备的 IPv4 和端口。每行都是一次独立验证，发送完成需等待对方实际下载。接收命令会自动下载指定地址发来的第一份附件，文件名冲突时保留原件。对端地址不具备身份认证能力。

```powershell
.\utalk-cli.exe --peer 192.0.2.10:2425 --file ".\中文 测试.txt"
.\utalk-cli.exe --peer 192.0.2.10:2425 --image .\sample.png
.\utalk-cli.exe --peer 192.0.2.10:2425 --receive-dir .\received --wait 180
.\utalk-cli.exe --peer 192.0.2.10:2425 --reject-file
```

附件命令默认超时 120 秒，`--wait` 可设为 1 至 600 秒。明文模式仅在收发附件时开启 TCP。不能把发现、文字发送和多个附件操作混用。收到拒绝、超时或传输中断时发送命令返回非零退出码。`--reject-file` 成功表示本地已发出拒绝通知。附件模式只打印协议类型、地址、进度和结果，不打印收到的聊天正文。

## 代码结构

[架构与维护指南](architecture.md) 包含各层依赖、消息流转、重试与退出顺序。运行 `scripts/check-architecture.ps1` 可检查依赖边界，`pnpm check` 运行全部本机检查。

| 路径 | 职责 |
| --- | --- |
| `crates/utalk-domain` | 联系人、群成员、消息、领域事件、文件清单与传输计划 |
| `crates/utalk-protocol` | IPMsg、内网通原生报文、uTalk 群消息信封和兼容样本 |
| `crates/utalk-core` | UDP 发现、Noise 加密通道、信任策略、去重、重试、TCP 文件收发和事件 |
| `crates/utalk-storage` | SQLite 事务、回执匹配、未读进度、文件索引、分页和检索 |
| `crates/utalk-service` | 文本和附件发送、引用转发、撤回、离线补发、群成员重试和会话调度 |
| `crates/utalk-mcp` | MCP 查询、发送和待办工具、标准输入输出，以及 Windows 命名管道和 macOS Unix 域套接字客户端 |
| `crates/utalk-cli` | 定向探测、交互文字收发和单次附件验证 |
| `src-tauri` | 桌面生命周期、命令、事件和本机回声助手 |
| `src/app`、`src/features` | 桌面导航、聊天、联系人、群聊、历史、传输、设置与 MCP |
| `src/api`、`src/types` | 类型化桌面命令、事件和共享数据类型 |
| `src/stores` | 会话状态、草稿、隐私与偏好 |
| `src/components`、`src/styles` | 复用控件、主题和分区样式 |
| `tests/support`、`tests/ui` | 隔离的桌面模拟、浏览器环境和分功能界面回归 |

可通过 `start_with` 注入实现 `Codec` 的编解码器，复用 UDP 引擎和桌面事件。当前版本使用一个 IPMsg 兼容编解码器处理两种版本标记。新协议若需要独立传输通道或认证流程，需另外实现相应传输与会话逻辑。
