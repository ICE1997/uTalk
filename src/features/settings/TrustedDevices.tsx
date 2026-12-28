import { useState } from "react";
import { ShieldCheck, Ban } from "lucide-react";
import { Button } from "@/components/ui/button";
import { deviceAction } from "@/stores/privacy";
import type { Peer } from "@/types/session";

export function DeviceList({
  devices,
  blocked = false,
}: {
  devices: Peer[];
  blocked?: boolean;
}) {
  const [confirm, ask] = useState<Peer>();
  const [error, fail] = useState("");
  const label = blocked ? "解除拉黑" : "取消验证";
  async function remove(p: Peer) {
    try {
      await deviceAction(blocked ? "unblock" : "forget", p);
      ask(undefined);
    } catch (e) {
      fail(String(e));
    }
  }
  return (
    <section className="security-section">
      <h3>
        {blocked ? <Ban /> : <ShieldCheck />}
        {blocked ? "黑名单" : "已验证设备"} <span>{devices.length}</span>
      </h3>
      {devices.length === 0 ? (
        <p>
          {blocked
            ? "这里会列出已拉黑的设备。"
            : "点击聊天标题下的加密状态，核对指纹后即可验证设备。"}
        </p>
      ) : (
        devices.map((p) => (
          <div key={p.fingerprint || p.addr} className="security-item">
            <div className="flex items-center gap-3">
              <div className="min-w-0 flex-1">
                <b className="block truncate">{p.nick}</b>
                <p>
                  {p.host} · {p.addr}
                </p>
              </div>
              <Button variant="outline" size="sm" onClick={() => ask(p)}>
                {label}
              </Button>
            </div>
            {p.fingerprint && (
              <code>
                {p.fingerprint
                  .toUpperCase()
                  .match(/.{1,8}/g)
                  ?.join(" ")}
              </code>
            )}
            {confirm === p && (
              <div className="security-confirm">
                <p>
                  {blocked
                    ? "解除后，此设备可以重新联系你。"
                    : "取消验证后，将不再阻止该设备使用旧版明文协议。请确认设备归属。"}
                </p>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => ask(undefined)}
                >
                  保留
                </Button>
                <Button size="sm" onClick={() => remove(p)}>
                  确认{label}
                </Button>
              </div>
            )}
          </div>
        ))
      )}
      {error && <small role="alert">{error}</small>}
    </section>
  );
}
