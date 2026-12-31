# uTalk 功能清单

按使用场景查能力和限制，按编号去 [ROADMAP.md](ROADMAP.md) 查缺口、复现步骤和验收标准。日常操作见 [使用说明](docs/guide.md)，协议实测见 [互通记录](docs/compatibility.md)，代码分层见 [维护指南](docs/architecture.md)。

**当前版本**　Windows 桌面版 1.7.0。2026-12-27 的首次审计基线为 `dadb7ca`。本版包括文件传输精简（`4505ae4`、`dadb7ca`）和 A01–A08 的修复，分阶段提交与验证见[路线图](ROADMAP.md)。

## 规划前先看这里

| 经常被重复提出的需求 | 已交付的部分 | 本版变化或现有限制 |
| --- | --- | --- |
| 全局搜索、定位、会话草稿、多选转发 | `ab97b83` 已引入，侧栏放大镜或 Ctrl + K 可用 | 已统一联系人匹配，见 A08 |
| 群发、建群、多人选择 | `14134ec` 已有群发与群聊入口。现有两种表单共用成员选择逻辑 | 共用搜索规则，保留各入口收件资格，见 A08 |
| 多目标、合并转发、仅重试失败项 | `2693ec4` 和 v0.26.0 已有。首次全部提交成功会自动关窗 | 已修复群发回执归属。转发与群发仍仅支持在线目标，见 A03、E01 |
| 离线发送 | v0.15.0 待发文字、v0.22.0 待发附件、v1.6.0 统一编辑器与顺序恢复 | 已修正离线回复上限和过期占位，见 A04、A05 |
| 附件中断恢复 | 单聊续传、原生群重试、逐人可靠传输均已存在 | 已修复完成状态并发写入。经典版群卡与单聊重邀的差异仍需实机核对，见 A01、V02 |
| 文件传输精简 | 当前源码的全局和会话文件页都使用四个筛选 | 侧栏和会话待处理已共用文件分类，见 A06、A07 |
| AI 直发 | v1.1.0 已取消草稿审批，v1.2.0 已有快捷授权 | 维护工具和授权的一致性，见 T03 |

**本次盘点共 42 项**，其中 34 项已实现，6 项部分实现，1 项待实测，1 项暂缓。

**状态读法**　“已实现”表示可以从列出的入口使用。“部分”表示同一场景有明确缺口或受渠道限制。“待实测”表示尚缺指定环境的验收。“暂缓”表示已决定延后。功能可用与所有客户端均已实测是两个独立判断。行尾证据指向实现或可复核的用例，历史版本的实测范围单列在文末。

## 同一条消息，换个入口会怎样

| 入口 | 收件人在线 | 收件人离线或通道未就绪 | 失败、重启与重试 |
| --- | --- | --- | --- |
| 桌面单聊 | 按设备能力发文字、引用、图文、文件、文件夹 | 设备身份符合条件时可入队，等原设备和对应通道 | 已确认待发可跨重启。单独文字和文字回复长期有效，含附件的整批共用 24 小时 |
| 逐条或合并转发 | 在线联系人、可发送的已加入群 | 不接受离线联系人。单聊前面已有待发时可能被拦截 | 只重试提交失败的项目。已提交后的送达结果在会话里看 |
| 群发消息 | 单独发给最多 32 位在线联系人，可含文字和文件 | 不能选离线联系人，已有待发的收件人可单独失败 | 按人显示结果。与转发的按项目重试不同 |
| 群内发文字 | 发给当前可达成员，按群协议展示结果 | 可为本条文字选择 24 小时内补发，支持引用和提及 | 任务可跨重启，核对成员后补发。未确认结果需人工核对 |
| 群内发附件 | 群文件卡片，部分原生群可选逐人可靠传输 | 仅符合条件的可靠传输可选自动补发 | 按成员重试。群卡重新邀请不保证复用已下载字节 |
| MCP | 在授权范围内直接发单聊、群聊、引用、图片或单文件 | 单聊 `send_message` 可排队，单聊引用和附件要求在线 | 仅本次运行，最多 24 小时。退出、停服或相关授权失效会取消等待，不能从桌面编辑 |

**几个重要区别**　草稿只表示未提交。待发表示本机保存、尚未投递。已提交或已发送不保证对方已收到。送达回执也不能证明对方读过或保存了文件。系统没有离线中转服务器，实际传输仍需双方可达。

## 功能矩阵

### 设备、网络与联系人

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| N01 | 已实现 | 设置 → 个人资料。默认使用设备名，可改昵称、内网通名片、部门与头像。名片修改受连接状态限制 | [资料](src/features/settings/ProfileSettings.tsx) · [用例](tests/ui/profile.cases.mjs) |
| N02 | 已实现 | 设置 → 网络与连接。网卡、自动上线、定向 IPv4、刷新、兼容或仅原生模式、连接诊断和日志。手动断开可停止重连 | [面板](src/features/settings/NetworkPanel.tsx) · [监测](src-tauri/src/network.rs) |
| N03 | 部分 | 联系人按部门分层展示，支持在线、离线、收藏、备注、分组及拼音、首字母、IP、组合词查询。内网通离线记录来自曾经发现的设备，无法凭空找回从未发现的离线好友 | [部门与筛选](src/features/contacts/) · [本机记录](crates/utalk-storage/src/directory.rs) |
| N04 | 已实现 | 单聊可核对设备指纹、标记身份变化、拉黑。内网通使用地址和自报标识，换址后可人工核对合并。昵称或相同 IP 不能单独证明身份 | [换址](src/features/settings/Relocation.tsx) · [设备用例](tests/ui/privacy.cases.mjs) |
| N05 | 已实现 | 主界面「本机测试」可用回声助手验证文本、在线文件收发和离线文字回显。回声助手不支持待发附件 | [回声](src-tauri/src/loopback.rs) · [待发用例](tests/ui/outbox.cases.mjs) |
| N06 | 暂缓 | 飞鸽兼容通道已有 IPMsg 文字和附件实现。飞秋特定版本尚缺独立验收，不承诺完整兼容 | [协议](crates/utalk-protocol/src/ipmsg/) · [实测范围](docs/compatibility.md) |

### 会话、输入与消息处理

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| C01 | 已实现 | 会话置顶、拖动排序、隐藏、免打扰、未读标记、全部已读、只看未读、@我、跳转首条未读。本机已读状态不等于远端已读回执 | [会话](tests/ui/conversations.cases.mjs) · [阅读位置](src/features/chat/useConversationHistory.ts) |
| C02 | 已实现 | 会话 → 待处理汇总待发、提醒、待办、群邀请、未确认及文件异常。文件与传输页共用分类，待发接管的中断由原任务提示，见 A07 | [汇总](src/features/chat/pendingThreads.ts) |
| C03 | 已实现 | 同一输入框编辑图文，支持粘贴、截图、自定义表情、拖入、重排、撤销、输入法和发送快捷键。重连保留本次选择。重启只恢复未发草稿的文字、引用和待补附件数 | [编辑器](tests/ui/composer.cases.mjs) · [草稿](src/stores/drafts.ts) |
| C04 | 已实现 | 已确认的桌面待发在 SQLite 中按会话排队。每个单聊与 MCP 共用 32 项，过期记录另留最近 32 项。复查设备、引用及文件快照。uTalk 的 4096 字正文限额独立于引用，内网通把引用前缀计入限额，见 A04、A05 | [调度](crates/utalk-service/src/outbox.rs) · [入队](crates/utalk-storage/src/outbox/composition.rs) |
| C05 | 已实现 | 原气泡可取消、编辑待发文字、重试明确失败项。会话设置可批量取消。原文删除或撤回会使未提交的引用失效。结果未知不自动补发，旧手动任务仍需确认 | [气泡操作](tests/ui/queued-actions.cases.mjs) · [存储](crates/utalk-storage/src/outbox/) |
| C06 | 已实现 | 消息菜单支持复制、引用、收藏、提醒、置顶、多选、删除。撤回受两分钟窗口、协议和原生文档标识限制。取消文件邀请无法删除对方已保存的文件 | [菜单](src/features/chat/ChatActions.tsx) · [撤回](crates/utalk-service/src/recall.rs) |
| C07 | 已实现 | 自动折叠可识别的内网通推广后缀，可查看原文。旧协议编码不兼容时提示修改 | [后缀处理](crates/utalk-storage/src/promotion.rs) · [原生单聊](tests/ui/native-chat.cases.mjs) |

### 查找、个人工具与转发

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| H01 | 已实现 | Ctrl + K 全局搜索，按类别找人、消息和文件，支持收藏和定位原文。与联系人、建群、群发、转发、MCP 自定义选人共用拼音和多词匹配，见 A08 | [全局检索](src/features/history/Library.tsx) · [联系人匹配](src/features/contacts/contactSearch.ts) |
| H02 | 已实现 | 会话内搜索、按日期跳转、分页回看、选取日期范围导出 TXT 或 HTML。导出为明文，包含附件名称，不复制附件内容 | [历史用例](tests/ui/history.cases.mjs) · [时间线](crates/utalk-storage/src/timeline.rs) |
| H03 | 已实现 | 输入 `/` 或 Ctrl + / 选择常用语。铃铛查看提醒与待办，可完成或定位原文。消息置顶、收藏和会话置顶有各自作用范围 | [个人工具](src-tauri/src/personal.rs) · [提醒](src/features/history/Reminders.tsx) |
| H04 | 已实现 | 多选最多 20 条，Shift 连选，Ctrl + Shift + F 转发。逐条或合并，预览后可发给多人。仅支持已完成的单文件、图片，文件夹需重新选择。合并记录在兼容端展示方式不同 | [计划与资格](src/lib/forwarding.ts) · [失败重试](src/features/chat/ForwardDialog.tsx) · [用例](tests/ui/forwarding.cases.mjs) |

### 群聊、群发与成员

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| G01 | 已实现 | 群聊 → 创建群聊。共用建群入口，按所选成员和协议能力选择 uTalk 群或内网通原生群。含群主最多 32 人。支持邀请、确认加入、改名、公告、移除、退出和解散 | [群表单](src/features/groups/RoomForm.tsx) · [群测试](tests/ui/groups.cases.mjs) |
| G02 | 待实测 | 互通群走内网通原生协议，需要匹配的设备标识、兼容模式和可用的群通道。已验证模拟经典版端点，真实三方组合见 V02 | [选人规则](src/features/groups/roomContacts.ts) · [混合群回环](crates/utalk-core/src/nwt_directory/groups/mixed.rs) |
| G03 | 已实现 | 群消息支持引用、@、图片、文件、成员详情和逐人状态。原生群 @ 依赖文本匹配，原生群文字没有送达回执。两个群协议均不提供群组端到端加密 | [原生群](tests/ui/native-groups.cases.mjs) · [成员状态](src/features/groups/DeliveryInfo.tsx) |
| G04 | 已实现 | 两类群可为单条文字选择补发。支持引用、提及、按成员停止或补发。混合图文、转发和 MCP 不使用这个开关。撤回、删除、离群会影响任务 | [群文字](crates/utalk-service/src/room_text.rs) · [成员任务](src/features/groups/RoomTextTasks.tsx) |
| G05 | 已实现 | 群聊 → 群发消息。按组筛选、跨组勾选、全选、去重、预览、逐人提交和跟踪结果。每人收到单聊，互相看不到名单。文字按本地项目编号、文件按传输 UID 跟踪，重复回执仅统计一次，见 A03 | [选择器](src/features/groups/RoomRecipients.tsx) · [结果](src/features/groups/BatchDelivery.tsx) |
| G06 | 已实现 | 已有原生群须接受邀请并等群主同步名单。提供同步重试、成员侧栏、个人免打扰和向选中成员分别发送文件的入口 | [群管理](src/features/groups/RoomPanel.tsx) · [群服务](crates/utalk-service/src/roster.rs) |

### 图片、文件与文件夹

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| F01 | 已实现 | 图片支持预览、缩放、旋转、切换、复制和另存。内网通原生单聊及群聊可合并连续图文。兼容端可能收到独立邀请。自动接收图片与普通附件接收分开控制 | [查看器](src/components/shared/ImagePreview.tsx) · [图片用例](tests/ui/images.cases.mjs) |
| F02 | 已实现 | 文件选择、拖入、目录预览、接收目录、同名处理、拒绝、暂停、继续、取消、另存与定位。邀请发出后仍需对方接收。连不上发送方时，内网通和双方都支持 `reverse/1` 的 uTalk 改由发送方回连 | [桌面文件](src-tauri/src/files.rs) · [传输操作](src/features/transfers/Transfers.tsx) |
| F03 | 部分 | 支持具备相应能力的 uTalk 单聊和群、内网通原生单聊和原生群文件夹。含嵌套目录、空子目录和零字节文件，整批目录需有非空文件。群发和转发可发给能接收文件夹的联系人和群。uTalk 群逐个发给在线且支持 `room-folder/1` 的成员。MCP 不支持文件夹 | [文件夹](crates/utalk-core/src/folders.rs) · [用例](tests/ui/folders.cases.mjs) |
| F04 | 部分 | 单聊中断后保留部分内容，重新邀请时选择原目录并校验。待发附件失联后可在有效期内再邀请两次。主动取消、强退、断电不保证保存断点。普通 IPMsg、内嵌图片无此自动续传 | [续传](crates/utalk-core/src/resume.rs) · [待发附件](crates/utalk-storage/src/outbox/attachments.rs) |
| F05 | 部分 | 原生群卡可按成员重试。兼容的经典版群可选「可靠传输」逐人发送单聊邀请，按需自动补发。含 uTalk 成员的互通群走群卡片。两条路径的续传能力见下表 | [群附件](crates/utalk-core/src/transfer/durable.rs) · [持久任务](crates/utalk-storage/src/group_jobs.rs) |
| F06 | 已实现 | 文件传输、聊天文件共用「全部、进行中、待处理、已完成」。来件等我接收归待处理，等对方或自动续传归进行中。取消、拒绝、过期保留在全部。混合结果的群卡优先待处理 | [界面分类](src/features/transfers/transferStatus.ts) · [分页前分类](crates/utalk-storage/src/files/scope.rs) |
| F07 | 已实现 | 方向、名称、图片筛选，勾选后批量接收、拒绝、暂停、恢复、重试或取消。可调并发、全局与单项限速、优先级。仅传输时显示实时速度。完成结果和待发认领在同一事务中更新。写入失败时有限重试，见 A01 | [批量目标](src/features/transfers/batchTargets.ts) · [传输回归](tests/ui/transfers.cases.mjs) |

### 桌面、隐私与本地数据

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| D01 | 已实现 | 六类设置共用固定面板。个人资料含原生名片，网络设置内含地址和诊断。支持浅色、深色、跟随系统、字号、密度、分栏和窗口位置 | [设置](src/features/settings/Preferences.tsx) · [外观用例](tests/ui/appearance.cases.mjs) |
| D02 | 已实现 | Windows 单实例、关闭到托盘、红点和未读总数、通知节流、唤回未读会话。登录启动与自动上线分别设置 | [托盘](src-tauri/src/tray.rs) · [启动选项](src-tauri/src/settings.rs) |
| D03 | 已实现 | 支持 uTalk 设备间的安全单聊与指纹核对、应用锁、闲置锁定和通知隐私。锁定期间仍可收消息。本地聊天数据库用 SQLCipher 加密，密钥由系统账户保护；明文兼容协议另有边界 | [安全连接](crates/utalk-core/src/secure.rs) · [应用锁](src-tauri/src/security.rs) |
| D04 | 已实现 | 设置 → 安全与隐私 → 备份。受保护的 `.utbackup` 限本机当前 Windows 账户和安装，归档上限 128 MiB。聊天、收藏、联系人、群、附件元数据、消息置顶、提醒和待办可恢复，附件实体、草稿、待发、私钥和偏好不随备份恢复 | [桌面备份](src-tauri/src/archive.rs) · [归档清单](crates/utalk-storage/src/archive.rs) |
| D05 | 已实现 | 成功还原会清空 MCP 客户端授权。常用语独立保留。新版自动备份含个人标记，已到期的提醒仅在列表显示。还原旧格式会清空置顶、提醒和待办，见 A02 | [还原与授权](src-tauri/src/mcp/history.rs) · [新旧格式回归](crates/utalk-storage/src/archive/tests.rs) |
| D06 | 已实现 | 支持保留期限、启动清理与断开后手动清理。活跃任务有保护条件。删除聊天记录不会删除磁盘上的文件 | [清理逻辑](crates/utalk-storage/src/archive.rs) · [设置](src/features/settings/Security.tsx) |

### MCP、命令行与交付

| 编号 | 状态 | 入口、能力与边界 | 证据 |
| --- | --- | --- | --- |
| M01 | 已实现 | 设置 → AI 与 MCP。默认关闭，支持只读、快捷或自定义授权、会话范围、文件范围、工具白名单、期限、撤权、密钥重置、配置检查和调用记录。旧草稿权限不自动升级为直发 | [授权](src/features/mcp/grantPolicy.ts) · [授权回归](tests/ui/mcp-grants.cases.mjs) |
| M02 | 已实现 | 22 个工具覆盖联系人、会话、消息检索、上下文、未读、增量、成员、传输、发送、事件与本机待办。事件仅唤醒，正文需另查。服务经本机 stdio 桥与桌面进程通信 | [工具定义](crates/utalk-mcp/src/tools.rs) · [桌面桥](src-tauri/src/mcp/) · [工具测试](crates/utalk-mcp/tests/stdio.rs) |
| M03 | 部分 | 授权后直接发单聊、群聊、引用、图片或单文件。支持 `request_id` 去重、`send_id` 查结果、指定群成员重试。普通文件最大 1 GiB，图片最大 16 MiB。MCP 等待、撤权和结果留存与桌面不同 | [发送调度](src-tauri/src/mcp/drafts/) · [发送用例](tests/ui/mcp-actions.cases.mjs) |
| M04 | 已实现 | 可从授权消息创建本机待办，关键词匹配与工具权限分别控制。`create_action`、`list_pending_actions`、`wait_for_events` 默认关闭 | [权限界面](src/features/mcp/McpTools.tsx) · [待办测试](src-tauri/src/mcp/assistant_tests.rs) |
| M05 | 已实现 | `utalk-cli` 用于发现、定向收发与回环验证，默认使用 IPMsg。`--secure-test` 使用临时身份。命令行不覆盖完整内网通桌面能力 | [CLI](crates/utalk-cli/src/main.rs) · [命令说明](docs/development.md#命令行) |
| M06 | 部分 | Windows x64 便携包包含桌面、CLI、MCP 和说明，另有 SHA-256 校验文件。另有 NSIS 配置，单独安装版未带 MCP 桥。版本与制品追溯见 T05 | [便携打包](scripts/release.ps1) · [安装配置](src-tauri/tauri.conf.json) |

## 互通证据能说明什么

| 组合 | 已有证据 | 不能据此承诺 |
| --- | --- | --- |
| 内网通经典版 3.4.3055 原生单聊 | [v0.9.8、v0.12.0、v0.19.0 记录](docs/compatibility.md) 覆盖关闭飞鸽互通、阻断 2425 后的原生收发，以及后续图文、撤回、文件与文件夹双向续传用例 | 所有版本行为相同，或能从一台全新设备发现从未上线的联系人 |
| 经典版接收原生群附件 | v1.1.0 同一 8,388,637 字节样本，普通群卡再次接收复用 **0** 字节。可靠传输在单聊点续传，复用 **3,440,640** 字节。v0.24.0 另测过文件夹跨发送引擎重启 | 普通群卡在经典版接收方向总能续传，或混合群也能切到相同的逐人通道 |
| uTalk 与内网通互通群 | v1.2.0 两个 uTalk 加一个模拟经典版端点，见[混合群测试](crates/utalk-core/src/nwt_directory/groups/mixed.rs) | 已通过真实经典版加两台 uTalk 的三方长期验收 |
| v1.6.0 发送恢复 | 本机经典版实测文字、图文回执及 108 字节 PNG 传输。重启、等待通道和防重复来自[两个 uTalk 原生端点](crates/utalk-service/src/delivery_tests/native.rs) | 经典版参与了整套重启测试，或已完成实体双机长测 |

详细样本、客户端和方向以 [互通记录](docs/compatibility.md) 对应版本为准。本次审计重跑的测试单独列在 [路线图](ROADMAP.md)，不把历史记录当成本次实测。

## 维护约定

- 规划前按入口、接收端和收发方向查表。已有能力只登记具体差异，例如“群发允许选择已知离线联系人”，避免再次立项“实现群发”。
- 改动功能时更新对应编号的入口、限制和至少一处实现或测试证据。编号不因移动章节而复用。新实机证据写入互通记录并注明版本、方向、环境。
- 缺口关闭后在路线图记录提交和验收结果，再更新这里的状态。只改结构、换入口或补验证时说明变化范围，保留先前的交付证据。
