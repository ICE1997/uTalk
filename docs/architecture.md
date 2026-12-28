# uTalk 架构与维护指南

从数据所属的位置判断改动应该放在哪里。设备和消息的含义由领域层定义，报文格式由协议层定义。通信核心拥有当前连接，存储层拥有持久化记录，服务层决定何时投递。桌面端负责操作系统集成、授权入口和界面事件。

## 前端模块与数据流

`src/main.tsx` 挂载锁屏和应用外壳。桌面端命令、事件通过 `src/api` 接入，React 组件按业务放在 `src/features`。跨功能的类型定义位于 `src/types`，使用 `import type` 引用。与单个命令耦合的请求和响应类型可放在对应的 API 模块中。

| 要修改的行为 | 从这里开始 |
| --- | --- |
| 侧栏与未读角标 | `app/App.tsx` 负责导航和弹窗，`app/navigation.ts` 按联系人快照计算未读数与邀请状态 |
| 联系人上线、断线和历史分页 | `stores/session.ts` 组装一个 Zustand store。子目录中的 `lifecycle` 订阅事件，`notices` 分发通知，`presence` 和 `updates` 更新对应数据，`history` 与 `paging` 管理异步请求 |
| 聊天输入、回看与定位 | `features/chat/Conversation.tsx` 组装界面，`ConversationComposer` 订阅草稿，`MessageHistory` 渲染列表，`useConversationHistory` 维护阅读位置，`useMessageActions` 处理消息操作 |
| 图片与附件 | `features/chat/attachments` 负责选择、预览和组合消息。原生文件选择结果只带令牌和元数据，转换成草稿时才标注内容类型 |
| 建群、邀请、回执 | `features/groups/roomContacts.ts` 计算可选成员，`RoomForm` 管理确认流程，`BatchDelivery` 和 `DeliveryRow` 更新投递状态 |
| 文件传输筛选 | `features/transfers/transferStatus.ts` 归类实时记录与待发附件，`useTransferArchive.ts` 合并分页和实时进度，`utalk-storage/src/files/scope.rs` 在分页前应用相同规则 |
| 传输批量操作 | `features/transfers/batchTargets.ts` 筛选目标，`batchActions.ts` 执行操作，`TransferBatch.tsx` 显示确认和结果 |
| MCP 客户端与授权 | `features/mcp/McpPanel.tsx` 管理面板，`GrantEditor` 编辑授权，`grantPolicy.ts` 生成和校验参数。实际权限由 Rust 端执行 |
| 主题和窗口适配 | `styles.css` 定义全局加载次序。基础规则在前，桌面和窄窗口适配、深色主题及下拉框兼容规则在后。延迟加载的面板可保留局部样式 |

### 接入命令与事件

1. 在 Rust 端注册命令，在对应 `src/api` 文件声明参数和返回值。无参数调用用 `query`，有参数调用用 `command`。在 `api/events.ts` 中用 `subscription` 声明事件，订阅者负责释放监听。
2. 同时影响消息、联系人和传输进度的数据用一次状态更新提交。切换会话、重新连接或断开时，让旧的分页请求失效。接收结果和处理异常前都要确认请求仍然有效。
3. 组件订阅需要展示的字段。更新联系人时替换发生变化的对象和外层映射，确保派生值可按引用复用。草稿、预览和传输进度只在相关组件更新。
4. 运行 `pnpm check:frontend` 检查前端依赖方向、静态循环、命令注册和事件名称，并执行 TypeScript 类型检查。名称检查不会验证 Rust 序列化结果，修改接口仍需核对可选参数、空值和返回结构。
5. 跨 IPC 的 Rust 类型带 `#[cfg_attr(feature = "ts", derive(ts_rs::TS))]`，由 ts-rs 生成到 `src/types/generated`（勿手改），`src/types/*.ts` 再导出或在其上补充前端约束。修改这些类型或在 `src-tauri/src/bindings.rs` 增加导出后运行 `pnpm gen:types` 并提交结果；`pnpm check:types`（两个 `check-all` 脚本都会运行）在生成结果过期时失败。`ts` 特性只在生成时启用，发布构建和 `utalk-mcp` 不依赖 ts-rs。仍为手写的类型：返回 `serde_json::Value` 的 MCP 接口（`types/mcp.ts`）、网络诊断（`types/diagnostics.ts`）、文件选择与名片等只在单个命令使用的结构。
6. 命令失败时返回 `CommandError { code, message }`（`src-tauri/src/error.rs`）。`message` 是界面显示的原文，`code` 是固定的小集合，前端 `CommandError` 的 `toString()` 返回 `message`。需要区分原因时判断 `code`，不要匹配提示文字。
7. `pnpm test:ui` 统一运行数据和界面测试。可用 `node --test tests/ui/native-groups.cases.mjs` 单独运行内网通群聊。浏览器场景使用 `tests/support/desktop.mjs` 提供的合成数据，覆盖真实 React 组件，不读本机用户数据库。

### 文件传输的分类与操作

- 同一文件只进入一个状态标签。收件邀请归「待处理」，发件邀请归「进行中」。群文件以需要手动处理的成员为先，全部成功才归「已完成」。自动重邀到期后根据成员状态重新分类。
- `recent_transfers` 还要载入较早的活动任务，包括收到的邀请和仍有成员传输的群卡。启动时加载的范围比「进行中」更广。不要用界面筛选替代它。
- 单聊中断时，存储层按传输 UID 确认是否已交由待发队列处理。标有 `outbox_managed` 的历史记录只在「全部」保留，继续发送和取消由待发任务负责。旧记录缺失关联信息时，不能凭文件名推断。
- 侧栏只数已创建且归为「进行中」的传输，群卡计一次。会话待处理、角标和文件页复用 `transferStatus`，随自动重邀期限刷新。尚未交给引擎的任务由待发列表负责。
- `History::finish_file` 先取得 SQLite 写锁，再核对待发认领并一起提交消息状态和附件。提交成功才从 `Journal` 移除传输 UID。数据库写入错误在同一事件位置有限重试，延时 50 和 200 毫秒。长锁等待后最多再试一次。重试只执行本地事务，持续失败沿用写入警告和重启核对流程。
- 操作栏根据当前勾选的任务和成员状态计算可用操作。确认后再次检查目标和接收目录，批量拒收、取消传输、取消等待分别执行。

## 单聊发送与恢复

`ConversationComposer` 在上下线时保留同一编辑器。附件选择凭据由桌面端的 `Link` 持有，限制数量、一次消费，不跨进程保存。草稿与已经确认的待发项分开存储。修改某一步时，请同时检查以下边界。

| 步骤 | 实现与约束 |
| --- | --- |
| 确认发送 | `features/chat/attachments/useComposition.ts` 在确认时复查会话与接收方。在线请求已经交给引擎后遇到断线，不再自动创建同一份待发消息。 |
| 转换和写入 | `src-tauri/src/composition/deferred.rs` 将选择令牌转换为文件快照，按对方能力划分图文段。引用归入第一段有正文的消息。`utalk-storage/src/outbox/composition.rs` 在同一事务校验上限、原文与设备，再写入整批。 |
| 容量与字数 | `reserve_outbox` 在同一写事务中过期、校验并预留本批容量。桌面和 MCP 共用每会话 32 项，过期历史另留最近 32 项。签名文字和内网通拼接图文的限制不同，编辑内网通待发引用时仅向前端返回 `body_limit`。 |
| 正文与附件 | `outbox` 保存顺序、身份、状态和期限。`outbox_files` 保存普通文件与文件夹快照，`outbox_content` 记录引用和图片数，`outbox_inline` 按位置保存文字、PNG 或磁盘图片快照。列表只取摘要。终态触发器清理内联内容，删除或撤回原文会使未提交的引用失效。 |
| 调度与提交 | `utalk-service` 的 `Delivery::send_direct` 和 `outbox` 按会话串行交接。先确定队首，再看文字、文件或文件夹通道。转发和群发按接收方检查积压，不会隐式转成待发。提交前核对原文和文件，磁盘图片只发送已核验的字节。结果未知时禁止自动补发。 |
| 继续处理 | 上线、通道变化、入队、编辑、取消、原文撤回或删除都会重新检查相应会话。桌面端按时间窗口查询已到期的任务，即使列表先标记过期也会唤醒对应会话。中断文件的再次邀请由重连触发。 |
| 气泡 | `features/chat/queueItems.ts` 统一计算排序、可用操作和状态。`QueuedTexts.tsx` 与 `Outbox.tsx` 使用同一套规则。编辑沿用原任务 ID、引用和期限。MCP 保留独立授权和运行时限制。 |

网络后台检查连续两次读到相同的网卡变化才切换监听，避免 DHCP 或 VPN 切换时短暂的空列表打断传输。恢复后刷新原生握手，实际投递仍要匹配设备指纹，或内网通原地址与设备标识。相关回归见[互通记录](compatibility.md)。

## 群发回执与备份兼容

- 群发文字由引擎把本地项目 ID 传给 `Journal`，不改变线上报文。文件沿用传输 UID。`Broadcast::submit` 按联系人返回提交成功的 ID 和提交失败项。界面在命令完成前暂存终态，完成后只消费所属 ID 一次。不要根据正文、文件名或时间匹配。
- `archive.rs` 的表序列只允许尾部追加。格式 1 含前 10 张表，格式 2 增加通讯录，格式 3 再增加消息标记和待办。还原在一个事务内替换全部归档表，旧格式没有的表会清空。还原前的保护副本始终使用当前格式。MCP 授权由 `change_history` 独立处理。
- 还原时把已到期的个人标记标为已通知。桌面加载标记只更新列表和角标，新增到期事件才弹出提示。常用语、待发任务与磁盘原文件不在归档内。

## 依赖方向

下图的箭头指向编译时依赖。MCP 进程与桌面端之间的虚线表示本机管道调用。`scripts/check-architecture.mjs` 按同一份允许清单检查实际依赖，`pnpm check:frontend` 和两个 `check-all` 脚本都会运行它。

```mermaid
flowchart TD
    desktop["utalk · Tauri"] --> host["utalk-mcp-host"]
    desktop --> service["utalk-service"]
    desktop --> store["utalk-storage"]
    desktop --> engine["utalk-core"]
    desktop --> domain["utalk-domain"]
    host --> contract["utalk-mcp-contract"]
    host --> service
    host --> store
    host --> engine
    host --> domain
    cli["utalk-cli"] --> service
    cli --> engine
    mcp["utalk-mcp · stdio"] --> contract
    mcp -.-> host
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
- `utalk-service` 的 `session` 负责一次连接的生命周期：`Session::start` 启动引擎（本地模式另带回声助手），推送传输限速和本人名片，创建 `Journal` 与 `Delivery` 并运行事件写入任务；`Session::close` 固定退出顺序，可重复调用。客户端实现 `Sink` 接收按日志顺序排列的通知，桌面端有界面和 MCP 两个实现。`Handoffs` 是按会话和群消息加锁的交接锁，由桌面端在整个进程内持有一份，传给每个会话、MCP 宿主和会话外的重试命令。
- `utalk-service` 的 `routing` 供桌面、MCP 发送路径和 CLI 共用。桌面开启 `history` 功能，使用 `compose` 和 `attachments` 解析引用、转发和文件来源，`outgoing` 选择群收件人，`recall` 和 `group_jobs` 协调撤回与重试。`utalk_service::Error` 保留失败原因，桌面命令和 MCP 分别转为对外错误。单独构建 CLI 时无需存储层。
- `utalk-mcp-contract` 只依赖 Serde，定义工具清单和本机端点命名。每个工具的参数是带类型的结构体，字段类型在反序列化时自校验并给出自己的 JSON Schema，因此 `tools/list` 公布的 schema、MCP 进程的预检和桌面端的解析来自同一份定义。`tests/fixtures/mcp-tools.json` 与工具分类由测试互相核对。
- `utalk-mcp-host` 是桌面进程内的 MCP 宿主：授权登记、本机通道（Windows 命名管道，macOS Unix 域套接字）、查询、发送和事件等待。它不依赖 Tauri，通过 `Desktop`（界面事件、待发队列唤醒）和 `Seal`（DPAPI 或钥匙串保护 `mcp.dat`）两个 trait 接入桌面端，测试不链接桌面应用。
- `src-tauri` 负责窗口、托盘、系统文件选择、本地授权和各服务的接线：`session.rs` 把保险库、房间名册和两个 `Sink` 交给 `Session`，`events.rs` 实现界面和 MCP 的 `Sink`，`mcp.rs` 注册设置命令并实现 `Desktop` 与 `Seal`，`protection.rs` 在启动时打开一次 `Protection` 并交给保险库。独立 `utalk-mcp` 进程只依赖契约包，请求桌面端执行操作，无法直接打开聊天数据库。

## 按改动定位代码

以下目录相对各 Rust 包的 `src/`。桌面端对应 `src-tauri/src/`。

| 要改的行为 | 首先查看 | 需要保持的约束 |
| --- | --- | --- |
| 建群、编辑、成员同步 | 核心的 `rooms/edits.rs`、`roster.rs`、`incoming.rs` | 确认群主和名册版本，区分经典版和 uTalk 群 |
| 群发图片或文件 | 核心的 `rooms/submission.rs`、`publish.rs`、`transfer/group_file.rs` | 使用 `prepare_image` 或 `prepare_file`。指定成员列表为空时必须拒绝，不能扩大到全群 |
| 传输排队、暂停或取消 | 核心的 `transfer/invitation.rs`、`scheduler.rs`、`lifecycle.rs` | 邀请名额与 TCP 工作任务分开计算。双方都有文件待发时需要为上传保留空位 |
| 传输完成或报错 | 核心的 `transfer/jobs.rs`、`failure.rs`、`completion.rs` | 先按任务 ID 验证尝试，再区分用户取消、连接中断和具体错误。错误文案只供展示 |
| 群投递状态与成员移除 | 存储的 `rooms/status.rs`、`delivery.rs`、`roster.rs` | 成员回执与消息状态在同一事务更新。重连期间的临时空名册没有撤销权限 |
| 离线发送与重试 | 服务的 `outbox.rs`、存储的 `outbox/` 和两层的 `group_jobs.rs` | 文字、附件、MCP 请求各自认领。相同收件人 UID 的迟到回执不能结算新一轮任务 |
| MCP 客户端与授权 | `utalk-mcp-host` 的 `authorization.rs`、`registry.rs`、`bridge.rs` 和 `history.rs`，设置命令在桌面的 `mcp.rs` | 先验证权限，随后在锁内更新授权和保存配置。目录身份变化时不能沿用原有标识 |
| MCP 工具与参数 | `utalk-mcp-contract` 的 `tools.rs`（清单、分类、默认授权）和 `args.rs`（字段类型与校验） | 新字段写成自校验类型，schema 与解析自动一致。改动分类时同步 `tests/fixtures/mcp-tools.json` |
| 连接启动与退出 | `utalk-service` 的 `session.rs`，桌面的 `session.rs`、`events.rs` | 退出顺序固定：停止投递、关闭引擎、排空写入任务、`Journal::finish`。引擎到写入任务的通道不设上限，`Session::backlog` 报告积压 |

### 内部类型和外部兼容

- 桌面命令和旧配置仍使用原字段名。`can_send_direct` 读写已有的 `can_draft`，队首调度参数 `move_to_front` 由命令字段 `first` 提供。修改内部命名时应一起检查旧配置反序列化、状态输出和命令参数。
- `TransferFailure` 只在当前传输事件中携带。经典版群文件的来源变更由 I/O 层的 `SourceChange` 标记，存储层据此生成安全摘要。旧记录缺少错误类型时仍展示已保存的内容，不通过匹配文字猜测原因。
- `MemberStatus` 表示单个成员的投递状态，`GroupStatus` 负责汇总。某位成员仍在排队时整条消息保持等待。经典版可能已展示缓存图片而没有拉取文件，这类成员保留 `sent`。旧数据库主表写入兼容值，读取时再结合成员明细还原。

## 一条消息的路径

1. 桌面命令、CLI 定向验证或桌面端的 MCP 处理器创建 `DirectText`。引用和转发按原会话查找，MCP 另行校验授权范围和有效期。
2. `engine/commands.rs` 在操作执行时比对当前设备身份。发送前会再次检查在线设备，避免地址被另一台设备接管后误发。群聊显式选人必须整组有效。
3. `engine/outgoing.rs`、`engine/incoming.rs` 和 `nwt/` 处理各自的通信路径，`engine/receipts.rs` 关联发送尝试及确认。命令被接受与对方确认收到是两个状态。
4. `journal` 按顺序处理事件。写入完成后，`utalk_service::session` 把通知依次交给 `Sink::observe`（MCP）、投递服务和 `Sink::publish`（界面，见 `src-tauri/src/events.rs`）。写入失败时上报警告。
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

- `Session` 为每个连接创建一个 `Delivery`。直聊和群聊各有固定数量的工作任务，同一会话的自动投递按顺序执行。队列会合并重复唤醒，执行中的会话再次收到唤醒后仍有下一轮处理。
- 上线和待发记录写入均可触发调度。执行时重读待发记录并检查设备身份，避免上线与写入交错造成漏发。群聊重试按群协调，撤回与发送交接按消息协调。
- 文件重试可复用持久化 UID。只有 UID 和当前 Tokio 任务 ID 都匹配时，传输结果才能发布文件或改变终态。握手、头像请求有独立处理路径。
- 断开时 `Session::close` 先通知投递服务停止，随后关闭引擎和回声助手。事件写入任务排空已收到的事件，等待投递任务退出，调用 `Journal::finish`，旧会话关闭后才允许重新绑定。引擎在自身任务内发出事件，不能等待，也不能丢弃需要落库的事件，所以这条通道不设上限。
- `utalk-mcp-host` 的 `drafts/` 分开处理参数、授权、来源复查、去重、发送和状态投影。重试与新请求都需经过原授权检查，请求参数在 MCP 进程和宿主两侧都按契约校验。

## 验证

日常改动可先运行相关包的测试，提交前在项目根目录运行 `pnpm check` 执行全量检查：Windows 调用 `scripts/check-all.ps1`（Windows PowerShell 5.1 或 PowerShell 7），macOS 和 Linux 调用 `scripts/check-all.sh`（另以 WebKit 运行界面测试）。两者都经 `pnpm check:frontend` 运行依赖检查。仓库没有托管 CI。单独运行时：

```powershell
. .\scripts\env.ps1
node scripts/check-architecture.mjs
cargo fmt --all --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

依赖检查会核对工作区各包的直接依赖，检查领域层、协议层、MCP 契约和存储层的依赖树，确认 MCP 宿主不依赖 Tauri，并在未启用桌面端的条件下解析 CLI 和 MCP 进程的实际依赖（MCP 进程不能引入存储、核心或服务层）。MCP 宿主的测试用 `cargo test -p utalk-mcp-host` 单独运行。变更协议或运行时行为时，可按需补跑以下检查。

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
