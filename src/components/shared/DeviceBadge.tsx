import { useState } from "react";
import {
  ShieldAlert,
  ShieldCheck,
  ShieldQuestion,
  ShieldOff,
  Ban,
  Check,
  Copy,
} from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogHeader,
  DialogDescription,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { Contact } from "@/types/session";
import { displayName, discoveryLabel } from "@/stores/session";
import { useSecurity, deviceAction } from "@/stores/privacy";

export function Fingerprint({
  value,
  label,
}: {
  value: string;
  label: string;
}) {
  const [state, set] = useState("");
  return (
    <div className="fingerprint">
      <div>
        <b>{label}</b>
        <button
          type="button"
          aria-label={"复制" + label}
          onClick={async () => {
            try {
              await navigator.clipboard.writeText(value);
              set("已复制");
            } catch {
              set("请手动复制");
            }
          }}
        >
          {state === "已复制" ? <Check /> : <Copy />}
          {state || "复制"}
        </button>
      </div>
      <code>
        {value
          .toUpperCase()
          .match(/.{1,8}/g)
          ?.map((block, i) => (
            <span key={i}>{block}</span>
          ))}
      </code>
    </div>
  );
}

// The badge shows only when it says something: encryption, a changed
// identity or a block. Plaintext (every 内网通 contact) is the norm and
// stays quiet; the card still opens from the chat menu's 设备与安全.
export function DeviceBadge({
  person: p,
  open,
  onOpenChange: set,
}: {
  person: Contact;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const [confirm, edit] = useState("");
  const [busy, wait] = useState(false);
  const [error, fail] = useState("");
  const [blocking, ask] = useState(false);
  const info = useSecurity((s) => s.info);
  const key = p.fingerprint;
  const verified =
    key && info?.policy.trusted.some((d) => d.fingerprint === key);
  const blocked = info?.policy.blocked.some((d) =>
    d.fingerprint ? d.fingerprint === key : d.addr === p.addr,
  );
  const label = blocked
    ? "已拉黑"
    : p.changed
      ? "身份变化"
      : !key
        ? p.native_chat
          ? "未验证"
          : "明文"
        : verified
          ? "加密 · 已验证"
          : "加密 · 未验证";
  const Icon = blocked
    ? Ban
    : p.changed
      ? ShieldAlert
      : !key
        ? ShieldOff
        : verified
          ? ShieldCheck
          : ShieldQuestion;
  async function act(action: "block" | "trust" | "unblock") {
    wait(true);
    fail("");
    try {
      await deviceAction(action, p, confirm);
      edit("");
      ask(false);
      if (action !== "trust") set(false);
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  const quiet = !blocked && !p.changed && !key;
  return (
    <>
      {!quiet && (
        <button
          className="device-badge"
          data-level={
            blocked || p.changed
              ? "alert"
              : !key
                ? "legacy"
                : verified
                  ? "verified"
                  : "private"
          }
          aria-label={"设备安全 · " + label}
          title="查看设备安全"
          onClick={() => {
            set(true);
            fail("");
            edit("");
            ask(false);
          }}
        >
          <Icon />
          <span>{label}</span>
        </button>
      )}
      <Dialog open={open} onOpenChange={set}>
        <DialogContent className="settings-dialog device-card">
          <DialogHeader>
            <DialogTitle className="pr-5 truncate">
              {displayName(p)} 的设备
            </DialogTitle>
            <DialogDescription>
              {p.native_chat
                ? "内网通" +
                  discoveryLabel(p) +
                  " · " +
                  p.addr.split(":")[0] +
                  ":9012" +
                  (p.native_file_port
                    ? " · 文件 TCP " + p.native_file_port
                    : "") +
                  (p.native_info?.folder_port
                    ? " · 文件夹 TCP " + p.native_info.folder_port
                    : "")
                : p.host + " · " + p.addr}
            </DialogDescription>
          </DialogHeader>
          <section className="device-state" data-warning={!!p.changed || !key}>
            <Icon />
            <div>
              <b>{label}</b>
              <p>
                {blocked
                  ? "已停止与这台设备收发消息。"
                  : p.changed
                    ? "与已验证的设备记录不一致，收发已暂停。请通过其他可信方式核对指纹，在安全设置中处理旧记录。"
                    : !key
                      ? p.native_chat
                        ? "内网通原生连接不提供 uTalk 的端到端加密和设备指纹验证。请勿发送敏感内容。"
                        : "此设备使用旧版协议，文字、图片和文件均为明文。请勿发送敏感内容。"
                      : verified
                        ? "单聊文字、图片与文件使用端到端加密。设备密钥变化时会暂停收发。"
                        : "单聊使用端到端加密。请与对方当面或通过可信渠道核对完整指纹，确认设备归属。"}
              </p>
            </div>
          </section>
          {key && <Fingerprint value={key} label="对方设备指纹" />}
          {key && info && (
            <Fingerprint value={info.fingerprint} label="我的设备指纹" />
          )}
          {key && !blocked && !verified && !p.changed && p.online && (
            <form
              className="verify-key"
              onSubmit={(e) => {
                e.preventDefault();
                void act("trust");
              }}
            >
              <label htmlFor="verify-end">
                核对完整指纹后，输入对方指纹末 8 位
              </label>
              <div className="flex gap-2">
                <Input
                  id="verify-end"
                  autoComplete="off"
                  maxLength={8}
                  placeholder="末 8 位"
                  value={confirm}
                  onChange={(e) => edit(e.target.value)}
                />
                <Button type="submit" disabled={busy || confirm.length !== 8}>
                  确认验证
                </Button>
              </div>
            </form>
          )}
          {error && <small role="alert">{error}</small>}
          {blocking ? (
            <div className="security-confirm">
              <p>拉黑后会中止当前传输。已有聊天记录将保留。</p>
              <Button variant="outline" onClick={() => ask(false)}>
                取消
              </Button>
              <Button disabled={busy} onClick={() => act("block")}>
                确认拉黑
              </Button>
            </div>
          ) : (
            <button
              className="block-device"
              disabled={busy}
              onClick={() => (blocked ? void act("unblock") : ask(true))}
            >
              <Ban />
              {blocked ? "解除拉黑" : "拉黑设备"}
            </button>
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}
