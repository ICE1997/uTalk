import { contactApi } from "@/api/contacts";
import { useEffect, useState, type FormEvent } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Camera, Check, ChevronDown, Monitor } from "lucide-react";
import { Menu } from "@base-ui/react/menu";
import { Button } from "@/components/ui/button";
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  loadPortrait,
  square,
  useOwnCard,
  type Card,
} from "@/components/shared/OwnCard";
import { SettingsPage } from "./SettingsPage";
import { useSession } from "@/stores/session";

export type ProfileDraft = Partial<Card> & {
  nick?: string | null;
  department?: string;
};
const statuses = ["在线", "忙碌", "开会中", "离开"];
const tones = ["online", "busy", "meeting", "away"];

/** The design's status pill: a dot, the label and a radio menu. */
function StatusMenu({
  value,
  disabled,
  change,
}: {
  value: number;
  disabled: boolean;
  change: (value: number) => void;
}) {
  return (
    <Menu.Root>
      <Menu.Trigger
        className="status-pill"
        aria-label="我的在线状态"
        data-value={value}
        disabled={disabled}
      >
        <i data-presence={tones[value]} />
        {statuses[value]}
        <ChevronDown aria-hidden />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner
          className="status-layer"
          side="bottom"
          align="end"
          sideOffset={6}
        >
          <Menu.Popup className="status-menu" aria-label="状态">
            <Menu.RadioGroup
              value={value}
              onValueChange={(v: number) => change(v)}
            >
              {statuses.map((label, i) => (
                <Menu.RadioItem key={label} value={i} closeOnClick>
                  <i data-presence={tones[i]} />
                  <span>{label}</span>
                  <Menu.RadioItemIndicator>
                    <Check aria-hidden />
                  </Menu.RadioItemIndicator>
                </Menu.RadioItem>
              ))}
            </Menu.RadioGroup>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

export function ProfileSettings({
  draft,
  change,
}: {
  draft: ProfileDraft;
  change: (value: ProfileDraft) => void;
}) {
  const { disconnect, inspect, configure, save } = useSession.getState();
  const customNick = useSession((s) => s.customNick);
  const deviceNick = useSession((s) => s.deviceNick);
  const mode = useSession((s) => s.mode);
  const busy = useSession((s) => s.busy);
  const network = useSession((s) => s.network);
  const { card, error: cardError } = useOwnCard();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);

  useEffect(loadPortrait, []);
  useEffect(() => {
    if (!network && isTauri()) void inspect().catch((e) => setError(String(e)));
  }, [inspect, network]);

  // Undefined follows the saved value. Null explicitly clears an avatar or nickname.
  const nick = draft.nick === undefined ? customNick : draft.nick;
  const nickLocked = !!mode && nick !== customNick;
  const name = (mode ? customNick : nick) ?? deviceNick;
  const avatar = draft.avatar === undefined ? card?.avatar : draft.avatar;
  const status = draft.status ?? card?.status ?? 0;
  const signature = draft.signature ?? card?.signature ?? "";
  const department = draft.department ?? network?.prefs.department ?? "";
  const cardChanged =
    card &&
    (card.avatar !== avatar ||
      card.status !== status ||
      card.signature !== signature);
  const normalized = department
    .split("/")
    .map((s) => s.trim())
    .join("/");
  const departmentChanged = normalized !== (network?.prefs.department ?? "");
  const nickChanged = !mode && nick !== customNick;
  const dirty = cardChanged || departmentChanged || nickChanged;

  function edit(patch: ProfileDraft) {
    setSaved(false);
    setError("");
    change({ ...draft, ...patch });
  }

  async function preview(file: File) {
    setPending(true);
    setSaved(false);
    try {
      edit({ avatar: await square(file) });
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (pending || busy || !dirty || !name.trim()) return;
    setPending(true);
    setError("");
    setSaved(false);
    const completed: string[] = [];
    try {
      if (departmentChanged && network) {
        await configure({ ...network.prefs, department: normalized });
        completed.push("部门");
      }
      if (cardChanged) {
        const updated = await contactApi.saveCard({
          card: { avatar, signature, status },
        });
        useOwnCard.setState({ card: updated });
        completed.push("名片");
      }
      if (nickChanged) save(nick);
      // A reconnect in the network panel may have locked an unsaved nickname.
      change(nickLocked ? { nick } : {});
      setSaved(true);
    } catch (e) {
      setError(
        (completed.length ? completed.join("和") + "已保存。" : "") + String(e),
      );
    } finally {
      setPending(false);
    }
  }

  return (
    <SettingsPage title="个人资料" busy={pending}>
      <form className="profile-panel" onSubmit={submit}>
        <div className="profile-summary">
          <span className="avatar">
            {avatar ? (
              <img
                alt="我的头像"
                className="own-portrait"
                src={"data:image/png;base64," + avatar}
              />
            ) : (
              "我"
            )}
          </span>
          <div className="min-w-0 flex-1">
            <strong className="block truncate">
              {name.trim() || deviceNick}
            </strong>
            <div className="flex flex-wrap items-center gap-x-3 text-xs">
              <label className="inline-flex items-center gap-1 cursor-pointer text-primary focus-within:underline hover:underline">
                <Camera size={14} aria-hidden />
                更换头像
                <input
                  disabled={!card || pending}
                  type="file"
                  className="sr-only"
                  accept="image/png,image/jpeg,image/webp"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    e.target.value = "";
                    if (file) void preview(file);
                  }}
                />
              </label>
              {avatar && (
                <button
                  type="button"
                  className="text-muted-foreground hover:underline"
                  disabled={pending}
                  onClick={() => edit({ avatar: null })}
                >
                  移除头像
                </button>
              )}
            </div>
          </div>
          <StatusMenu
            value={status}
            disabled={pending || !card}
            change={(v) => edit({ status: v })}
          />
        </div>
        <div className="setting-card profile-fields">
          <Field>
            <div className="flex items-center gap-2">
              <FieldLabel htmlFor="nick">显示昵称</FieldLabel>
              {mode && nickLocked && (
                <small className="text-xs text-muted-foreground">待保存</small>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Input
                id="nick"
                required
                maxLength={24}
                value={name}
                disabled={!!mode || busy || pending}
                onChange={(e) => edit({ nick: e.target.value })}
              />
              {mode && (
                <Button
                  type="button"
                  variant="outline"
                  disabled={busy || pending}
                  onClick={() => {
                    setSaved(false);
                    void disconnect();
                  }}
                >
                  断开后修改
                </Button>
              )}
            </div>
            {(mode ? customNick : nick) !== null && (
              <div className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
                <Monitor className="size-3.5 shrink-0" aria-hidden />
                <span title={deviceNick} className="truncate">
                  设备名称 · {deviceNick}
                </span>
                {!mode && (
                  <button
                    type="button"
                    className="shrink-0 text-primary hover:underline"
                    disabled={busy || pending}
                    onClick={() => edit({ nick: null })}
                  >
                    使用设备名称
                  </button>
                )}
              </div>
            )}
          </Field>
          <Field>
            <FieldLabel htmlFor="my-department">我的部门</FieldLabel>
            <Input
              id="my-department"
              value={department}
              maxLength={98}
              disabled={pending || !network}
              placeholder="总部/研发/平台"
              onChange={(e) => edit({ department: e.target.value })}
            />
          </Field>
          <Field>
            <FieldLabel htmlFor="my-signature">个性签名</FieldLabel>
            <Input
              id="my-signature"
              value={signature}
              maxLength={128}
              disabled={pending || !card}
              onChange={(e) => edit({ signature: e.target.value })}
            />
          </Field>
        </div>
        <div className="flex items-center justify-between gap-3">
          {error || cardError ? (
            <p role="alert" className="text-xs text-destructive wrap-anywhere">
              {error || cardError}
            </p>
          ) : (
            <p
              role="status"
              className={
                saved ? "text-sm text-primary" : "text-xs text-muted-foreground"
              }
            >
              {saved ? (nickLocked ? "其他资料已保存" : "资料已保存") : ""}
            </p>
          )}
          <Button
            type="submit"
            className="min-w-20"
            disabled={pending || busy || !dirty || !name.trim()}
          >
            保存
          </Button>
        </div>
      </form>
    </SettingsPage>
  );
}
