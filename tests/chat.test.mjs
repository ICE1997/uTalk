// 统一入口串行运行场景，共用一个浏览器，避免多个 Edge 进程争抢资源。
// 单独调试一个功能可执行 node --test tests/ui/contacts.cases.mjs。
import "./ui/conversations.cases.mjs";
import "./ui/contacts.cases.mjs";
import "./ui/network.cases.mjs";
import "./ui/profile.cases.mjs";
import "./ui/appearance.cases.mjs";
import "./ui/privacy.cases.mjs";
import "./ui/composer.cases.mjs";
import "./ui/images.cases.mjs";
import "./ui/native-chat.cases.mjs";
import "./ui/history.cases.mjs";
import "./ui/forwarding.cases.mjs";
import "./ui/groups.cases.mjs";
import "./ui/native-groups.cases.mjs";
import "./ui/outbox.cases.mjs";
import "./ui/queued-actions.cases.mjs";
import "./ui/folders.cases.mjs";
import "./ui/transfers.cases.mjs";
import "./ui/mcp-grants.cases.mjs";
import "./ui/mcp-tools.cases.mjs";
import "./ui/mcp-actions.cases.mjs";
