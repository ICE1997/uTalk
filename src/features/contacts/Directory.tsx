import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { reloadHistory, useSession } from "@/stores/session";

export function Directory({
  disabled,
  pending,
  finish,
}: {
  disabled: boolean;
  pending: (active: boolean) => void;
  finish: (message: string, failed?: boolean) => void;
}) {
  const [confirm, setConfirm] = useState(false);
  const mode = useSession((s) => s.mode);
  const count = useSession(
    (s) => Object.values(s.peers).filter((p) => p.remembered).length,
  );
  if (!count) return null;

  async function clear() {
    pending(true);
    finish("");
    try {
      const deleted = await invoke<number>("clear_nwt");
      await reloadHistory();
      finish("已清除 " + deleted + " 条通讯录记录");
      setConfirm(false);
    } catch (e) {
      finish(String(e), true);
    } finally {
      pending(false);
    }
  }
  return (
    <div className="mt-4 border-t pt-3">
      <div className="network-heading">
        <strong>本机内网通通讯录 · {count} 人</strong>
        {(!confirm || mode) && (
          <Button
            size="sm"
            variant="outline"
            disabled={!!mode || disabled}
            aria-label="清除本机内网通通讯录"
            onClick={() => setConfirm(true)}
          >
            清除
          </Button>
        )}
      </div>
      {mode ? (
        <p className="hint">断开连接后可清除。</p>
      ) : (
        confirm && (
          <>
            <p className="hint">
              清除所有名片？聊天记录、备注和手动分组会保留。
            </p>
            <div className="mt-2 flex justify-end gap-2">
              <Button
                variant="outline"
                size="sm"
                disabled={disabled}
                onClick={() => setConfirm(false)}
              >
                取消
              </Button>
              <Button
                size="sm"
                variant="destructive"
                disabled={disabled}
                onClick={() => void clear()}
              >
                确认清除
              </Button>
            </div>
          </>
        )
      )}
    </div>
  );
}
