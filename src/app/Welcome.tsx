import { Radio, Settings, Terminal, Unplug } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Empty,
  EmptyHeader,
  EmptyTitle,
  EmptyDescription,
  EmptyContent,
} from "@/components/ui/empty";
import { useSession } from "@/stores/session";
import bubbles from "@/bubbles.svg";

export function Welcome({ settings }: { settings: () => void }) {
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const busy = useSession((s) => s.busy);
  const targeted = useSession((s) => s.network?.prefs.broadcast === false);
  const note = waiting || (!mode && targeted ? "仅向定向地址发送上线通知" : "");
  const { connect, disconnect, refresh } = useSession.getState();
  return (
    <Empty className="welcome">
      {/* Narrow windows hide the sidebar here, so settings stay reachable. */}
      <Button
        variant="ghost"
        size="icon"
        className="welcome-settings"
        aria-label="设置"
        title="设置"
        onClick={settings}
      >
        <Settings />
      </Button>
      <img src={bubbles} alt="" />
      <EmptyHeader>
        <EmptyTitle role="status">
          {waiting
            ? "等待重连"
            : !mode
              ? "连接局域网"
              : mode === "local"
                ? "本机测试中"
                : "局域网已连接"}
        </EmptyTitle>
        {note && <EmptyDescription>{note}</EmptyDescription>}
      </EmptyHeader>
      <EmptyContent>
        <Button
          disabled={busy}
          onClick={() => (mode ? refresh() : connect("lan"))}
        >
          <Radio data-icon="inline-start" />
          {waiting ? "立即重试" : mode ? "刷新联系人" : "开始发现"}
        </Button>
        {mode ? (
          <Button disabled={busy} variant="outline" onClick={disconnect}>
            <Unplug data-icon="inline-start" />
            断开连接
          </Button>
        ) : (
          <Button
            disabled={busy}
            variant="outline"
            onClick={() => connect("local")}
          >
            <Terminal data-icon="inline-start" />
            本机测试
          </Button>
        )}
      </EmptyContent>
    </Empty>
  );
}
