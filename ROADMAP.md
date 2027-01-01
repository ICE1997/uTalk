# uTalk 路线图与审计记录

**当前版本 1.10.0**　首次审计的 A01–A08 已在 1.7.0 修复，功能现状见 [FEATURES.md](FEATURES.md)。以下按原编号列出提交和验证入口。复现时请区分 1.6.0 的审计基线 `dadb7ca` 和 1.7.0 的修复版本 `0865d27`。

## 1.10.0 变更

- uTalk 之间：群文件夹（能力 `room-folder/1`，`Wire::Folder`，每位在线成员单独拉取）；收不到时请发送方反向连接（能力 `reverse/1`，命令 247，票号只在有等待中的下载时发放）。群发和转发可带文件夹。
- 网络：扫描其他私有网段（9011 类型 5/6 探测，只保留有应答的 /24），保存后自动发现；保存的网段或地址后来成了本机网段时连接照常，跳过该项。
- 发布：GitHub 上的应用内更新（签名清单 `latest.json`，没有清单视为已是最新；macOS 先装后退出，Windows 安装失败时重启旧版，便携版只打开发布页）；macOS 另出 arm64 包，Release 工作流有 `MACOS_CERTIFICATE` 时用 “uTalk Local Signing” 签名，更新后钥匙串不再询问。
- 存储：备份格式 5/6，加入 `relocations` 和 `shakes`；保留期清理跳过排队转发和引用的原消息；地址合并后超过 32 条的队列一次发完。
- 传输：文件夹比较不看目录修改时间；`.utalk-….part` 名称收发都拒绝，校验不过或一周未继续的断点删除，磁盘满时保留断点。
- 两轮审计（存储、传输、网络、桌面与 MCP）的问题已修，设计层面的局域网冒充和资源耗尽未改。
- Rust 测试 515 项；`pnpm test:ui` Chrome、WebKit 各 189 项。2027-01-01 用 `utalk-cli` 在真机上验证了经 WSL NAT 的反向连接收文件夹和 Mac 到 Windows 的中文文件夹。

## 1.9.2 变更

- 内网通（3.4.3055 静态分析，见[互通记录](docs/compatibility.md)）：收发密聊（`HIDE_RECORD`，不入库，只发 `Notice::Secret`；发送仅限文字，需对方名片声明 `HIDE_RECORD`，切换会话后关闭）、离线消息（`OFFLINE`+`MSG_TIME`，按原时间保存，文档 UUID 去重）、单聊离线文件和文件夹（`file2`，经单聊端点 5004/5006）。名片声明 `OFFLINE_MSG`、`OFFLINE_FILE`、`HIDE_RECORD`。回应跨网段扫描（9011 类型 5 回类型 6）。内网通发现运行时上线包以 `1@shiyeline` 开头，经典版不再列出飞鸽条目。排队 30 秒以上的文字和图文以 `OFFLINE` 1 和排队时间发出（schema v12 `outbox.queued_ms`）。接收密聊、离线消息、离线文件和文件夹、飞鸽条目已在 WSL NAT 实验端点实测；2026-12-31 用两台正式安装的 1.9.2 复测了飞鸽条目、双向密聊、排队原时间和离线文件重放去重。扫描未测。
- 原生会话：已建立的会话接受对方重连；关闭日志记录存活时采样的 RTT、丢包和最后收到时间；IPMsg 介绍期间保持在线。
- MCP：发送记录（schema v11 `mcp_sends`）带消息和传输，重启后可查；`wait_for_send`；调用日志。存储升级只重建变更的对象，关闭前完成 checkpoint。
- Rust 测试 494 项；`pnpm test:ui` Chrome 178 项。

## 1.9.1 变更

- 本地运行日志（`tauri-plugin-log`，2 MB 轮转保留 5 个），主动发送和图片自动接收的失败不再被吞掉。
- 振屏提示行存入聊天记录（schema v10 `shakes`）；振屏先弹窗；主动发送默认开启；窗口不再随 `scrollIntoView` 整体滚动；菜单栏图标按系统尺寸重绘。
- 振屏、主动发送、正在输入、签名已与内网通实测，见[互通记录](docs/compatibility.md)。

## 1.9.0 变更

- 内网通互通：内置表情（运行时从本机导入，不入库不打包）、反向文件连接、心跳与会话续期、旧版握手兼容、成员代邀（3012）、振屏（1007）、主动发送（1010/1014 `OP` 2）、正在输入（1008）、已读回执（1006）、签名即时更新（1002）、离线回放应答（1022/1023）。协议依据和待实测项见 [互通记录](docs/compatibility.md)。
- 聊天记录用 SQLCipher 加密（schema v9 新增换址记录表）。IPC 类型由 ts-rs 从 Rust 生成。
- `pnpm test:ui` 共 174 项，macOS 上 Chrome 与 WebKit 各跑一遍；Windows 上 `pnpm check` 全部通过。

## 1.8.0 变更

- 新增 macOS 版（桌面端、`utalk-mcp` 桥接程序、DMG 打包），数据保护改用钥匙串密钥，MCP 本机通道改用 Unix 域套接字。界面按新设计改版，默认启动后自动上线。
- `pnpm test:ui` 共 152 项，macOS 上另以 `UTALK_BROWSER=webkit` 运行。全部本机检查用 `pnpm check`（`scripts/check-all.sh` / `scripts/check-all.ps1`）一次运行，仓库没有托管 CI。
- 发布脚本核对每个 `tauri*.conf.json` 的版本和窗口标题，默认拒绝从有未提交修改的工作区构建。macOS 脚本只取本版本的 DMG，并用 `codesign --verify --deep --strict` 检查应用。

## 1.7.0 已交付

| 项目 | 修复和边界 | 提交和回归 |
| --- | --- | --- |
| A01 文件状态 | 写事务内完成消息、附件和认领更新，提交后移除 UID。首次邀请及终态写入短暂失败时按事件顺序重试，不重发网络邀请。持续失败仍会警告，崩溃前未能提交的结果需核对 | `c968f5d`、`4d9ecb5` · [并发、故障注入、回滚与重启](crates/utalk-storage/src/journal/transfers/tests.rs) |
| A02 本地备份 | 格式 3 保存消息置顶、提醒和待办。兼容读入格式 1、2，提前说明旧档缺失的标记。自动保护副本用格式 3。已到期标记不再触发通知 | `e2392b1` · [新旧归档与失败回滚](crates/utalk-storage/src/archive/tests.rs) · [取消和恢复提示](tests/ui/privacy.cases.mjs) |
| A03 群发回执 | 按收件人和本次提交的文字项目 ID、文件 UID 关联终态。早到回执先暂存，重复和其他批次事件不计入，项目编号只在本机传递 | `a2e58b0`、`1e485e6`、`2e0af5c` · [混合提交](src-tauri/src/rooms.rs) · [多批次交错](tests/ui/groups.cases.mjs) |
| A04 回复字数 | 按目标协议、图文分段和引用前缀计算。签名单聊可写满 4096 字，120 字摘要的内网通单聊可写 3973 字。待发编辑由存储提供上限 | `417ff5c` · [正文与编辑](tests/ui/outbox.cases.mjs) · [连续图文](tests/ui/images.cases.mjs) |
| A05 待发容量 | 单聊桌面和 MCP 共用 32 个非过期名额，在同一事务内处理过期、容量校验和整批写入。另留最近 32 项过期记录。结果未知和未过期失败项保留，不自动重发 | `57ffb58`、`b809aa3` · [并发与跨入口容量](crates/utalk-storage/src/outbox/quota_tests.rs) |
| A06、A07 传输状态 | 已创建的传输按文件页「进行中」计算侧栏角标，每个群卡计一次。纯待发不计。会话待处理复用文件分类，托管中断交给原待发任务，自动重邀到期刷新 | `11fd7e1` · [角标、会话和文件筛选](tests/ui/transfers.cases.mjs) |
| A08 联系人检索 | 姓名、备注、分组、拼音、IP 和多词共用匹配逻辑，在线要求、协议和授权范围仍由各入口决定 | `a431613` · [大部门与中文输入](tests/ui/contacts.cases.mjs) · [授权选人](tests/ui/mcp-grants.cases.mjs) |

## 1.7.0 验证

- A01 并发回归连续五轮通过。每轮同时保存 80 个文件完成结果和更新 320 次常用语，合计 400 个文件均记录为已完成。故障注入另覆盖首次邀请、终态写入、待发回滚、重启和可恢复中断。这些测试无法推算实际故障率。
- Rust 工作区常规测试 325 项通过，28 项按定义跳过。另跑十万消息、一万联系人、两个本机端点重启及图文通道恢复专项，均通过。格式、Clippy（含关闭 history 的服务构建）及 Rust 依赖检查通过。
- `pnpm test:ui` 共 143 项全部通过，含 125 个 Edge 界面场景和 18 个单元用例。前端类型和架构检查覆盖 140 个模块、93 个命令、8 个事件。界面测试使用模拟桌面接口，不接触真实聊天。
- WSL2 隔离网络 18 项用例通过。Windows 回环运行 60 秒，完成 63 轮重连，核对 24,641,615 字节。详见[互通记录](docs/compatibility.md)。专项结果与常规测试有重叠，不能直接相加。
- Windows x64 便携包由 `0865d27` 构建，ZIP 的 SHA-256 为 `5a6cfc0f6758ca5508d430161497468dd1574a778777a981ec88408a2badc1c5`。解压核对桌面、CLI、MCP 和文档，使用包内 CLI 在两个回环端点加密传输 276,000 字节的合成文件，收发内容哈希一致。

## 仍待处理

- T01 至 T05 和 E01 已完成（见下表）。T06 随修复按场景拆夹具，不单独立项。
- V01 实体双机 8 小时、V02 真实经典版三端互通仍缺实机证据。E02 飞秋保持暂缓。下一版未排期。

## 1.6.0 审计基线与复现方法

以下至 A08 保留的是 2026-12-27 在 `dadb7ca` 上的原始现象、调用链和验收目标。修复后的预期结果见上表。P0 表示发布前优先处理的数据一致性风险，P1 为影响判断或操作的缺口，P2 为体验与维护项。

### A01 · P0 · 文件已完成，记录仍可能处于等待

对应 F07。**存储层复现**。在独立 SQLite 库中模拟发送文件完成，同时更新常用语。每轮 80 个完成事件，另一个任务做 320 次写入。相同工作量串行执行时没有失败。

| 对照条件 | 每轮完成状态写入失败数 | 复查数据库 |
| --- | --- | --- |
| 原版，先写完常用语再逐个完成文件 | 0 | 等待 0 项 |
| 原版，两项并发，连续五轮 | 25、4、25、15、43 | 每轮残留的等待项数与失败数相同 |
| 仅在临时副本把事务起点改为 `BEGIN IMMEDIATE` | 串行 0，并发五轮均 0 | 每轮等待 0 项 |

失败返回 SQLite `code 5 / database is locked`。这是刻意制造竞争的存储层测试，不能推算日常发生率，也没有验证网络传输失败或文件字节丢失。临时对照未改动仓库实现。

- [History::finish_file](crates/utalk-storage/src/files.rs) 开启事务，先在 [complete_attachment](crates/utalk-storage/src/outbox/attachments.rs) 读待发认领，再写消息和附件。并发写入可能使事务无法升级为写事务。
- [Journal::tracked_transfer](crates/utalk-storage/src/journal/transfers.rs) 在提交前移除跟踪 UID。[write_events](src-tauri/src/events.rs) 将写入错误转换为警告。需检查失败时如何保留待处理事件。
- **复现方法**　从基线的 [存储测试样本](crates/utalk-storage/src/files/tests.rs) 构造独立测试。在 `History::open` 打开的临时库中用 `append` 写入 80 条发件消息，分别关联唯一 UID、长度 3、阶段 `waiting` 的附件。把内存对象改为 `Completed`、`done=3`。在同一个 `tokio::test` 中用 `tokio::join!` 并发执行两个循环，一个按顺序调用 `finish_file`，另一个逐次自动提交 `UPDATE quick_replies SET body=? WHERE id=1`。收集每次调用结果并统计仍为 `waiting` 的附件，使用新记录重复。先串行跑一轮作对照。
- **验收**　补可控写入交错测试，覆盖普通发送、被认领待发文件、可恢复中断和数据库暂时不可写。消息状态、附件和待发认领在同一事务中一致更新。写入失败后能恢复且不会重复发邀请。重启复查结果。评估锁等待对其他会话的影响，不能仅以一次压力测试通过为结论。

### A02 · P1 · 还原会清除跟随消息的个人信息，确认框未列全

对应 D04、D05、H03。**存储层复现，提示静态核对**。临时库用同一条消息建立收藏、置顶、稍后提醒和待办。调用 `backup` 后立即在原库 `restore`，消息与收藏各保留 1 行，`message_marks` 和 `message_actions` 各从 1 行变为 0。

[备份表清单](crates/utalk-storage/src/archive.rs) 没有这两张表，替换消息时会触发[级联删除](crates/utalk-storage/src/schema.sql)。还原前自动备份使用相同格式。[确认框](src/features/settings/Security.tsx) 已提示聊天、联系人和 MCP 授权变化，未列出消息置顶、提醒、待办。常用语独立保留。

**验收**　备份和还原前明确列出保留项、排除项和还原会清除的项目。分别验证用户取消、成功、写入失败回滚和旧格式。若决定纳入归档，另定格式兼容和过期提醒规则，防止恢复后重复提醒。不要将“备份已生成”解释为所有数据都能恢复。

### A03 · P1 · 同一联系人的另一条同文消息被计入群发结果

对应 G05。**模拟桌面复现**。依照[群发用例](tests/ui/groups.cases.mjs) 群发文字和一份文件，林清的结果为 2/2。保持结果页打开，经模拟接口 `window.mcpMessage` 注入另一条不同 ID、相同正文的发件，结果变成 **3/2**。`send_batch` 只调用一次。已复现的是回执归属错误，没有证据表明重复发送。

[useBatchDelivery](src/features/groups/BatchDelivery.tsx) 先按联系人和正文或文件名收集事件，再用消息 ID 和文件 UID 更新。建议在[群发提交](crates/utalk-service/src/attachments.rs)与事件之间建立可核对的批次关联。

**验收**　同时提交相同正文、同名不同文件、MCP 发件和两个独立批次，交错返回命令结果、回执、进度及重复事件。每个事件只归入所属项目，成员分母稳定，失败项不会混入其他批次。

### A04 · P1 · uTalk 离线引用回复被提前拦截

对应 C04。**模拟桌面复现**。引用恰好 120 字的消息，uTalk 联系人在线时 4096 字正文可提交。切为离线，3973 字可提交，3974 和 4096 字被禁发。此处观察的是发送按钮状态。

[编辑器](src/features/chat/ConversationComposer.tsx) 对所有待发草稿都加上摘要和 3 个格式字符。[存储实现](crates/utalk-storage/src/outbox/composition.rs)只对内网通拼接后的消息计算该开销。[signed_reply_keeps_its_full_body_limit](crates/utalk-storage/src/outbox/composition_tests.rs) 已覆盖存储侧。

**验收**　签名单聊离线引用正文 4096 字可提交，4097 字拒绝且保留草稿。内网通 120 字摘要时保持 3973/3974 的边界。覆盖在线切离线、待发编辑和图文分段。

### A05 · P1 · 32 条已过期记录会占满本会话待发名额

对应 C04、C05。**存储层复现**。用有效设备身份排入 32 条文本，在临时库把期限调到过去并读取列表。32 条均显示已过期，新提交返回 `InvalidPending`。移除一条后成功。过期只改状态，[文本](crates/utalk-storage/src/outbox/text.rs)、[图文](crates/utalk-storage/src/outbox/composition.rs)、[附件](crates/utalk-storage/src/outbox/attachments.rs)、[MCP](crates/utalk-storage/src/outbox/mcp.rs) 的配额查询和[界面计数](src/features/chat/Conversation.tsx)都包括保留记录。

**建议及验收**　区分可投递容量和历史保留上限。32 条已过期后可新排 1 条，32 条有效等待时仍拒绝新任务。跨桌面与 MCP、整批入队、同时取消或过期均不超额。结果未知和失败记录保留可核对，不能因释放名额自动重发。

### P1 · 同一文件在三个入口判断不同

对应 C02、F06、F07。**模拟桌面复现**。文件页已使用四类口径，以下两处仍有独立判断。

| 编号 | 操作与现象 | 验收 |
| --- | --- | --- |
| A06 | 用 `mockTransfer` 注入发出的图片，`stage=waiting`、`image_acknowledged=true`、`done=0`。文件页将其归为「已完成」，「进行中」和「待处理」均为空，[侧栏角标](src/app/App.tsx)仍为 1 | 先定义角标表示的范围。已确认且无需操作的图片不计活跃数，排队、群成员部分完成、撤回和重启后分别核对 |
| A07 | 注入已托管中断 `cancelled + interrupted + outbox_managed`，再注入完成的新邀请，队列为空。[会话筛选](src/features/chat/pendingThreads.ts)仍标记传输异常，[文件页](src/features/transfers/transferStatus.ts)待处理为空 | 托管旧记录不重复报错。保留真正待接收、失败、未确认消息、群邀请、提醒和待办的提示。旧记录缺 UID 关联时不能用同名推断已恢复 |

### A08 · P2 · 不同找人入口的搜索结果不一致

对应 N03、H01、G05。**模拟桌面复现**。同一个在线联系人“林清”，输入 `LQ` 在[联系人](src/features/contacts/contactSearch.ts)能找到，在 [Ctrl + K 的联系人分类](src/features/history/Library.tsx)和[群发选择器](src/features/groups/RoomRecipients.tsx)找不到。[转发选择器](src/features/chat/ForwardDialog.tsx)也有独立的子串匹配逻辑，属于静态核对。

**验收**　共用姓名、备注、拼音、首字母、IP、分组和多词匹配规则。相同候选集合里命中一致。在线要求、设备身份、协议能力、可选数量、是否允许群目标仍由各入口判断。补大部门和中文输入法用例。

## 重复项与精简决策

| 看起来重复的内容 | 核对结果 | 建议 |
| --- | --- | --- |
| 群发、建群、转发的选人器 | 前两者已共用 [RoomForm](src/features/groups/RoomForm.tsx)、[RoomRecipients](src/features/groups/RoomRecipients.tsx) 与 [useRoomRecipients](src/features/groups/roomContacts.ts)。转发还能选择群，资格不同 | A08 已统一匹配。选择资格继续分别维护，无需重做界面 |
| 侧栏角标、会话待处理、文件待处理、单聊待发送 | 分别用于总览、找会话、处理文件、管理原任务。文件子状态已共用分类 | A06、A07 已交付。保留各自作用范围，避免再建独立管理中心 |
| 群文件卡片与逐人可靠传输 | 接收位置、经典版续传能力、互通群资格不同 | 保留两个选择。仅在可选时解释差异，不能把普通重传标成续传 |
| 用户头像、个人资料、内网通名片、网络设置 | 头像是设置快捷入口，个人资料已含名片，网络连接已归入设置 | 不再立项合并这几项。继续保留定向地址和必要诊断 |
| `drafts` 内部命名和旧版审批文档 | 当前 MCP 已能按权限直发，旧名称仍用于源码和授权迁移，历史测试记录描述的是当时版本 | 保留迁移测试与历史证据，不恢复审批，不为统一命名改动对外配置 |
| 过去删除的入口 | 内网通联系人导入、手动断点管理、独立待发送中心、待发设置已退出当前流程 | 沿用本机发现与缓存、自动续传、气泡操作。保留取消和异常核对能力 |

## 技术债与待验证风险

以下是代码审阅结果，不计入上面的复现数。先证实用户影响再安排重构。

| 编号 | 证据与风险 | 最小验证或交付条件 |
| --- | --- | --- |
| T01 · 已解决 | **不同入口的发送顺序**。`3598f98`、`1b6e488`（2026-12-27）起，桌面发送、编辑框提交、转发和群发、单文件重发、待发队列和 MCP 待发都先取同一会话的 `Handoffs::direct`，在锁内用 `has_pending` 检查。该检查也计入 MCP 行，有排队时新消息入队或拒绝，不越序 | `delivery_tests.rs` 的 `desktop_retry_and_broker_respect_a_folder_waiting_for_its_channel` 覆盖文件夹在队首等通道时的重发、MCP 文字、桌面新消息、取消后依次放行和重复上线；`live_text_joins_the_backlog_but_forwarding_and_other_peers_do_not` 覆盖群发、转发和桌面发送的先后。撤权见 `utalk-mcp-host` 的 `isolation_revoke_reopen_and_remove_grants_before_restore` |
| T02 · 已解决 | **传输分类与性能**。`e5d642e`（2026-12-27）起前后端读同一份 `tests/fixtures/file-status.json` 核对分类（含部分失败、等待接收、自动重邀过期、图片回执、托管中断），成员进度与卡片列表分开渲染 | 2026-12-31 在 Mac 复测：1 万条 8 人群附件，SQL 首页 3 ms、翻页 3 ms、稀疏「需处理」首页 145 ms、空的「进行中」184 ms、搜索 21 ms；前端首屏 235 ms、翻页 197 ms，进度连续变化时每帧 16.7 ms，输入 29 ms。复现：`group_file_pages_benchmark`（`--ignored`）和 `tests/performance/group-files.mjs` |
| T03 · 已解决 | **MCP 工具定义分散**。`839d882`（2026-12-28）起工具定义集中在 `utalk-mcp-contract`，桥接进程和桌面端都从这里取；架构检查限制它不依赖运行时 crate | `categories_and_defaults_match_the_settings_contract` 和授权界面的 `mcp-tools.cases.mjs` 都读 `tests/fixtures/mcp-tools.json`，核对工具名、分类和默认禁用项；`schema_and_parser_agree` 核对参数。撤权后等待项不投递见 T01 |
| T04 · 已解决 | **大库备份与还原**。桌面端分块流式备份（每块约 1 MiB），无总量上限。2026-12-31 用 25 万条中文消息（库 721 MiB、备份 235 MiB）实测：备份 3.5–6 秒、峰值内存 25 MiB；还原原需 166–214 秒、峰值内存 553–1443 MiB，原因是逐行维护三字片段索引，以及单条 `DELETE FROM messages` 把所有被删行留在内存里。改为清空并一次重建索引、分批删除后，还原约 90 秒、峰值内存 71 MiB。空间预检原按「当前库 + 备份 × 2」，新装机还原时实际峰值达备份的 5.9 倍，已改为 × 10 | `src-tauri` 的 `large_history_round_trip`（手动运行，分 fill/backup/restore/fresh 阶段）复现上述数字；`restore_rebuilds_search_once_and_keeps_it_on_failure` 验证还原后搜索正确、中途失败时索引和触发器不变。磁盘写满时事务整体回滚，不替换现有记录 |
| T05 · 已解决 | **发布可追溯性**。`1b6e488` 起发布脚本记录提交号、工作区是否有未提交改动和逐文件校验值，拒绝未提交的工作区；GitHub Release 每个包附带 `.sha256` 和 `release.json` | 便携版与安装版的 MCP 可用性未单独复核 |
| T06 · P2 | **测试和维护成本**。[群协议回环用例](crates/utalk-core/src/nwt_directory/groups.rs)、[历史集成测试](crates/utalk-storage/tests/history.rs)和[模拟桌面](tests/support/desktop.mjs)集中承载多种场景。模拟事件不能证明真实 Tauri 序列化与回执时序 | A01、A03 已补真实存储和事件顺序测试。后续随修复按场景拆夹具，保留现有统一测试入口。没有证据支持再做一次全项目重构 |

## 验收缺口与候选扩展

| 编号 | 状态 | 目标和边界 |
| --- | --- | --- |
| V01 | 待实测，按既定安排后补 | 两台获准的实体机连续运行 8 小时，包含睡眠唤醒、网卡切换、DHCP 换址、VPN 和中断续传。记录版本、收发两侧消息 ID、重复数、文件摘要、断点沿用量、重连耗时与资源趋势。身份变化不得误投。回环脚本不能代替这项验收 |
| V02 | 待实测 | 两个 uTalk 加真实内网通经典版组成互通群，记录建群、名单同步、掉线重入、撤回和附件结果。另开仅支持逐人可靠传输的组合做对照，分方向记录复用字节和完整文件校验。经典版普通群卡从头下载属已知边界 |
| E01 | 已交付（`1b6e488`） | 转发给已知离线设备时逐人入队（`forward_direct`），原消息撤回或删除会使目标队列失效，与单聊共用待发队列和顺序 |
| E02 | 已暂缓 | 飞秋指定版本互通。只有取得对应客户端或脱敏样本后才单列验收。现有内网通和 IPMsg 用例不能替代 |

## 1.6.0 审计时的测试记录

**范围**　审阅 `dadb7ca` 及其提交历史、产品说明、互通记录、前端入口、8 个 Rust 包和测试。重点追踪“选择收件人 → 提交 → 排队 → 回执 → 历史”和“备份 → 还原”。没有读取真实聊天数据库，没有向任何联系人发送测试消息。审计覆盖主要流程和高风险边界，未逐行证明所有分支正确。

| 检查 | 本轮结果 | 能证明的范围 |
| --- | --- | --- |
| `pnpm check:frontend`、`scripts/check-architecture.ps1` | 139 个 TypeScript 模块、93 个桌面命令名、8 个事件名、8 个 Rust 包通过 | 静态依赖、类型和注册名称 |
| `pnpm test:ui` | 130 项通过，含 112 个 Edge 界面场景、18 个前端单元用例 | React 页面与模拟桌面接口，不发送真实网络消息 |
| `cargo fmt --all --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings` | 通过 | 格式及静态检查 |
| `cargo test --locked --workspace` | 314 项通过，28 项按测试定义跳过 | 常规工作区回归。下列专项会重用部分用例，不相加 |
| `cargo test --locked -p utalk-storage -- --ignored --test-threads=1` | 另跑十万消息、一万原生联系人两项，均通过 | 合成数据库场景 |
| `scripts/test-native.ps1 -WslDistribution Ubuntu-24.04` | 通过，含 WSL2 隔离网络的 18 项测试 | 原生编解码、历史及回环。未重跑单独的双端重启专项，也未启动真实经典版 |
| `scripts/test-stability.ps1 -Seconds 60` | 本机回环 63 轮，核对 24,641,615 字节 | 短时断开重连和文件核验 |
| 本轮定向复查 | 5 个界面现象和 3 个存储行为，见 A01–A08 | A03、A04、A06、A07、A08 使用 [Edge 模拟桌面](tests/support/screen.mjs) 与合成事件。A01、A02、A05 在源码临时副本和临时库执行。它们是额外复现，不属于上面的常规通过数 |

Windows PowerShell 下先在仓库根目录执行 `. .\scripts\env.ps1`。基准版本可用 `git show dadb7ca:路径` 查看。完整开发环境和专项测试见 [开发与测试](docs/development.md) 及 [互通记录](docs/compatibility.md)。本轮未修改程序行为、发行版本或安装包。

## 防止重复立项

1. 先查 [功能清单](FEATURES.md) 的编号和入口，再核对当前源码、最近提交、自动化用例和最近一次实机记录。
2. 提案写清楚“用户在哪一步遇到什么结果、现有能力还差什么、怎么验收”。归到修复、验证、精简或扩展。没有可说明的差异就不再立项。
3. 修复时先保存能复现问题的用例。完成后记录实际提交、验证命令和仍未覆盖的环境，更新功能状态。只有实机证据才能关闭相应实机验收项。
