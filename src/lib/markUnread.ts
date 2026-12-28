import { messageApi } from "@/api/messages";
import { useSession, useView } from "@/stores/session";

// 先写入未读标记，再使用当前会话快照，避免异步返回时覆盖新消息。
export async function markUnread(key: string) {
  const id = await messageApi.unread({ key });
  const view = useView.getState();
  if (view.selected === key) view.select("");
  useSession.setState((s) => {
    const current = s.peers[key];
    return !current
      ? s
      : {
          peers: {
            ...s.peers,
            [key]: {
              ...current,
              unread: Math.max(1, current.unread),
              first_unread: current.first_unread ?? id,
            },
          },
        };
  });
}
