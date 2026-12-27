import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { future, lastMinute, localMinute } from "./mcpDates";

const sections = [
  [
    "联系人与消息",
    {
      list_contacts: "联系人",
      list_conversations: "会话列表",
      search_messages: "搜索消息",
      get_messages: "读取消息",
      list_unread: "未读消息",
      get_new_messages: "读取新增消息",
      list_mentions: "提到我的消息",
      get_conversation_context: "会话上下文",
    },
  ],
  [
    "群成员与传输",
    {
      list_group_members: "读取群成员",
      list_transfers: "传输列表",
      get_transfer_status: "查询传输状态",
      list_attachment_roots: "读取授权目录",
    },
  ],
  [
    "消息发送与记录 · 需开启对应权限",
    {
      send_message: "发送单聊消息",
      send_group_message: "发送群聊消息",
      send_reply: "引用回复",
      send_attachment: "发送图片或文件",
      get_send_status: "查询发送状态",
      list_sends: "查看发送记录",
      retry_send: "重试群聊发送",
    },
  ],
  [
    "待办与事件 · 默认关闭",
    {
      list_pending_actions: "读取待办",
      create_action: "创建本机待办",
      wait_for_events: "订阅事件",
    },
  ],
] as const;

export const toolNames: Record<string, string> = Object.assign(
  {},
  ...sections.map(([, group]) => group),
);
export const totalTools = Object.keys(toolNames).length;
const defaults = Object.keys(toolNames).filter(
  (name) =>
    !["list_pending_actions", "create_action", "wait_for_events"].includes(
      name,
    ),
);
export const allowedTools = (tools?: string[] | null) => tools ?? defaults;
export function supportsRule(tools: string[] | null) {
  return ["wait_for_events", "get_new_messages", "create_action"].every(
    (tool) => allowedTools(tools).includes(tool),
  );
}

export function ToolPicker({
  tools,
  change,
  disabled,
}: {
  tools: string[] | null;
  change: (tools: string[] | null) => void;
  disabled: boolean;
}) {
  const selected = allowedTools(tools);
  return (
    <div>
      <details className="mcp-tools">
        <summary>
          工具权限 · {tools ? "自定义" : "默认"} {selected.length}/{totalTools}
        </summary>
        <div className="mcp-tool-content">
          <p className="mcp-caption">
            发送消息、发送附件和读取群成员还需开启上方对应权限。重试群聊发送需要群聊发送、群成员读取及原发送工具权限。
          </p>
          <p className="mcp-caption">
            订阅事件通过长轮询接收更新，不含消息正文。同时允许「读取新增消息」「创建本机待办」「订阅事件」后，可设置自动创建待办的关键词。关闭任一项会清除关键词。
          </p>
          <div className="mcp-actions">
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={disabled || !selected.length}
              onClick={() => change([])}
            >
              清空选择
            </Button>
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={disabled || !tools}
              onClick={() => change(null)}
            >
              恢复默认工具
            </Button>
          </div>
          <div className="mcp-tool-list">
            {sections.map(([name, group]) => (
              <fieldset key={name} disabled={disabled}>
                <legend>{name}</legend>
                <div>
                  {Object.entries(group).map(([tool, title]) => (
                    <label key={tool}>
                      <input
                        type="checkbox"
                        checked={selected.includes(tool)}
                        onChange={(e) =>
                          change(
                            e.target.checked
                              ? [...selected, tool]
                              : selected.filter((item) => item !== tool),
                          )
                        }
                      />
                      <span>
                        {title}
                        <code>{tool}</code>
                      </span>
                    </label>
                  ))}
                </div>
              </fieldset>
            ))}
          </div>
        </div>
      </details>
      {!selected.length && (
        <p className="file-error" role="alert">
          请至少选择一个工具。
        </p>
      )}
    </div>
  );
}

export type Expiry = {
  mode: "permanent" | "hour" | "day" | "week" | "custom";
  custom: number | null;
};

export function deadline(value: Expiry, now: number) {
  if (value.mode === "permanent") return null;
  if (value.mode === "custom") return value.custom;
  return now + { hour: 1, day: 24, week: 168 }[value.mode] * 3_600_000;
}

export function ExpiryEditor({
  value,
  change,
  disabled,
  now,
}: {
  value: Expiry;
  change: (value: Expiry) => void;
  disabled: boolean;
  now: number;
}) {
  return (
    <div className="mcp-expiry">
      <label>
        授权有效期
        <select
          disabled={disabled}
          value={value.mode}
          onChange={(e) =>
            change({ ...value, mode: e.target.value as Expiry["mode"] })
          }
        >
          <option value="permanent">永久有效</option>
          <option value="hour">1 小时</option>
          <option value="day">1 天</option>
          <option value="week">7 天</option>
          <option value="custom">自定义到期时间</option>
        </select>
      </label>
      {value.mode === "custom" ? (
        <>
          <label>
            到期时间（本地）
            <Input
              type="datetime-local"
              disabled={disabled}
              value={localMinute(value.custom)}
              required
              max={lastMinute}
              onChange={(e) =>
                change({
                  ...value,
                  custom: e.target.value
                    ? new Date(e.target.value).getTime()
                    : null,
                })
              }
            />
          </label>
          {!future(value.custom, now) && (
            <p role="alert" className="file-error">
              请选择未来的到期时间，或修改授权有效期。
            </p>
          )}
        </>
      ) : (
        <p className="mcp-caption">
          {value.mode === "permanent"
            ? "授权一直有效，可随时撤销。"
            : "从保存授权时起计时，到期后自动停止访问。"}
        </p>
      )}
    </div>
  );
}
