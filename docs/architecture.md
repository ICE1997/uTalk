# Rust 架构与维护指南

从数据所属的位置判断改动应该放在哪里。设备和消息的含义由领域层定义，报文格式由协议层定义。通信核心拥有当前连接，存储层拥有持久化记录，服务层决定何时投递。桌面端负责操作系统集成、授权入口和界面事件。

## 依赖方向

下图的箭头指向编译时依赖。MCP 进程与桌面端之间的虚线表示本机管道调用。

```mermaid
flowchart TD
    desktop["utalk · Tauri"] --> service["utalk-service"]
    desktop --> store["utalk-storage"]
    desktop --> engine["utalk-core"]
    desktop --> domain["utalk-domain"]
    cli["utalk-cli"] --> service
    cli --> engine
    mcp["utalk-mcp · stdio"] -.-> desktop
    service --> store
    service --> engine
    service --> domain
    store --> domain
    engine --> protocol["utalk-protocol"]
    engine --> domain
    protocol --> domain
```

- `utalk-domain` 的运行依赖只有 Serde。它定义联系人、群成员、文档标识、消息、偏好、事件、文件清单和传输计划。消息和传输记录直接使用领域类型，临时传输计划仍跳过序列化。
- `utalk-protocol` 的 `ipmsg`、`nwt`、`utalk` 模块分别负责 IPMsg、内网通原生格式和 uTalk 群消息信封。无套接字的协议测试使用 `crates/utalk-protocol/tests/fixtures`。
- `utalk-core` 持有套接字、身份、在线路由、回执和传输任务。`Handle` 提交命令，单个引擎任务更新对应连接的状态。安全通道、内网通会话、群聊和传输各自维护协议状态。
- `utalk-storage` 通过 `journal` 消费领域事件，使用 `append` 和 `timeline` 写入和还原消息。数据库事务、迁移、任务认领和索引查询在此维护。它在工作区内只依赖 `utalk-domain`，存储测试直接构造事件。真实 UDP 收发到落库的集成测试位于 `utalk-service/tests/journal.rs`。
- `utalk-service` 的 `routing` 供桌面、MCP 发送路径和 CLI 共用。桌面开启 `history` 功能，使用 `compose` 和 `attachments` 解析引用、转发和文件来源，`outgoing` 选择群收件人，`recall` 和 `group_jobs` 协调撤回与重试。`utalk_service::Error` 保留失败原因，桌面命令和 MCP 分别转为对外错误。单独构建 CLI 时无需存储层。
- `src-tauri` 负责窗口、托盘、系统文件选择、会话生命周期和本地授权。独立 `utalk-mcp` 进程通过管道请求桌面端执行操作，无法直接打开聊天数据库。

## 一条消息的路径

1. 桌面命令、CLI 定向验证或桌面端的 MCP 处理器创建 `DirectText`。引用和转发按原会话查找，MCP 另行校验授权范围和有效期。
2. `engine/commands.rs` 在操作执行时比对当前设备身份。发送前会再次检查在线设备，避免地址被另一台设备接管后误发。群聊显式选人必须整组有效。
3. `engine/outgoing.rs`、`engine/incoming.rs` 和 `nwt/` 处理各自的通信路径，`engine/receipts.rs` 关联发送尝试及确认。命令被接受与对方确认收到是两个状态。
4. `journal` 按顺序处理事件。写入完成后，`src-tauri/src/events.rs` 将通知交给 MCP、界面和投递服务。写入失败时上报警告。
5. 经典版单聊图文仍按分段记录。写入和历史读取共用 `DocumentId`，从原有 `device` 值派生可选的 `document_id`，无需添加数据库列。通知按会话合并连续分段。

## 通信核心的状态归属

每个连接只有一个引擎任务写入会话状态。`engine/runtime.rs` 轮询套接字、命令和定时器，单个 UDP 套接字出错时只延后它自己的下一次读取。`incoming.rs` 判定报文是否可以接收，`commands.rs` 处理本地请求。

| 模块 | 负责的状态和约束 |
| --- | --- |
| `engine/discovery.rs` | 公告和原生发现通道 |
| `engine/peers.rs` | 地址、在线时间和身份索引。地址新增、替换、下线时同步更新索引。身份键只用于找候选，仍需核对设备和通道。多个地址均符合替换规则时沿用原先的遍历顺序 |
| `engine/messaging.rs`、`receipts.rs` | 包号、有限的去重窗口和回执。只记录已接收的包，重复包仍可获得确认 |
| `engine/groups.rs`、`rooms/` | 群会话、成员和原生群通道 |
| `engine/security.rs` | 设备身份、信任策略和安全通道 |
| `transfer/` | 文件邀请、下载、续传和传输任务生命周期 |

## 文件准备与并发读取

- `Handle` 在提交群发送命令前打开文件。同次提交内，`transfer/group_file.rs` 按路径复用图片。经典版群图片在计算摘要时写入匿名临时文件，后续拉取同一份内容。临时目录需要容纳快照，最后一个引用释放后临时文件随之关闭。重试重新打开和验证来源。
- 普通群文件保留已打开的文件句柄，拉取时核对大小和修改时间。每位成员的传输标识、进度和续传偏移独立。`transfer/upload.rs` 在定位和读块期间保护共享文件游标，等待网络时释放锁。
- 选择跳过同名文件时，`transfer/acceptance.rs` 在引擎任务外查询文件系统。结果返回后核对邀请实例和等待状态，即使重试复用了 UID，过期的检查结果也不能取消新任务。

## 并发与退出

- `session.rs` 为每个连接创建一个 `Delivery`。直聊和群聊各有固定数量的工作任务，同一会话的自动投递按顺序执行。队列会合并重复唤醒，执行中的会话再次收到唤醒后仍有下一轮处理。
- 上线和待发记录写入均可触发调度。执行时重读待发记录并检查设备身份，避免上线与写入交错造成漏发。群聊重试按群协调，撤回与发送交接按消息协调。
- 文件重试可复用持久化 UID。只有 UID 和当前 Tokio 任务 ID 都匹配时，传输结果才能发布文件或改变终态。握手、头像请求有独立处理路径。
- 断开时先通知投递服务停止，随后关闭引擎和回声助手。事件写入任务排空已收到的事件，等待投递任务退出，调用 `Journal::finish`，旧会话关闭后才允许重新绑定。
- `src-tauri/src/mcp/drafts/` 分开处理参数、授权、来源复查、去重、发送和状态投影。重试与新请求都需经过原授权检查。

## 验证

在项目根目录使用 PowerShell 7。日常改动可先运行相关包的测试，提交前执行全量检查。

```powershell
. .\scripts\env.ps1
.\scripts\check-architecture.ps1
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

依赖检查会核对工作区各包的直接依赖，检查领域层、协议层和存储层的依赖树，并在未启用桌面端的条件下解析 CLI 和 MCP 的实际依赖。变更协议或运行时行为时，可按需补跑以下检查。

```powershell
cargo test --locked -p utalk-protocol
cargo test --locked -p utalk-service --no-default-features
.\scripts\test-native.ps1 -WslDistribution Ubuntu-24.04
.\scripts\test-stability.ps1 -Seconds 60
.\scripts\test-performance.ps1 -Runs 5
cargo test --locked -p utalk-storage -- --ignored --test-threads=1
```

性能脚本会编译 Windows x64 发布模式的核心库测试，在同一进程内对照旧算法与当前实现，汇总各轮耗时的中位数。断言覆盖查询结果、图片摘要和读取字节数，不设置易受机器负载影响的耗时门槛。

原生回环脚本使用 WSL 中的独立网络环境和固定端口，需要预装对应发行版与 Rust 的 `x86_64-unknown-linux-musl` 目标。回环用例、桌面宿主测试和真实客户端双机验收的覆盖范围不同，实机步骤见[兼容性记录](compatibility.md)。
