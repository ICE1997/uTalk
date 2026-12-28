import { Portrait, loadPortrait } from "@/components/shared/OwnCard";
import { useEffect } from "react";
import { useSession } from "@/stores/session";

export function SelfCard({ open }: { open: () => void }) {
  useEffect(loadPortrait, []);
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const name = useSession((s) => s.customNick ?? s.deviceNick);
  const online = !!mode && !waiting;
  return (
    <button
      type="button"
      className="self-card profile"
      onClick={open}
      title={name + " · 个人设置"}
      aria-label="个人设置"
    >
      <span className="self-avatar">
        <Portrait />
        <i data-active={online} />
      </span>
      <span className="identity">
        <strong>{name}</strong>
        <small>
          {waiting
            ? "等待重连"
            : mode === "local"
              ? "本机测试"
              : mode === "lan"
                ? "在线 · 局域网已连接"
                : "未连接"}
        </small>
      </span>
    </button>
  );
}
