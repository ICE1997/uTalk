import { settingsApi } from "@/api/settings";
import { desktopEvents, type ArchiveProgress } from "@/api/events";
import { Select } from "@/components/ui/select";
import { useState } from "react";
import {
  ShieldCheck,
  LockKeyhole,
  Archive,
  Ban,
  Download,
  History,
  KeyRound,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { SettingsPage } from "./SettingsPage";
import {
  checkLock,
  deviceAction,
  useSecurity,
  type SecurityInfo,
} from "@/stores/privacy";
import type { Peer } from "@/types/session";
import { useSession, reloadHistory } from "@/stores/session";
import { refreshMarks } from "@/stores/personal";
import { Fingerprint } from "@/components/shared/DeviceBadge";
import { isMac } from "@/lib/platform";

function DeviceList({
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

function Privacy({ info }: { info: SecurityInfo }) {
  const [minutes, setMinutes] = useState(info.minutes);
  const [days, setDays] = useState(info.days);
  const [previews, show] = useState(info.previews);
  const [current, oldPin] = useState("");
  const [pin, newPin] = useState("");
  const [confirm, repeat] = useState("");
  const [consent, agree] = useState(false);
  const [busy, wait] = useState(false);
  const [status, note] = useState("");
  const changing = minutes !== info.minutes || !!pin;
  const shorter = days > 0 && (!info.days || days < info.days);
  async function save() {
    if (pin !== confirm) {
      note("两次 PIN 输入不一致");
      return;
    }
    wait(true);
    note("");
    try {
      const updated = await settingsApi.privacy({
        minutes,
        days,
        previews,
        current,
        pin,
      });
      useSecurity.setState({ info: updated });
      show(updated.previews);
      oldPin("");
      newPin("");
      repeat("");
      agree(false);
      note("隐私设置已保存");
    } catch (e) {
      note(String(e));
    } finally {
      wait(false);
    }
  }
  return (
    <form
      className="security-body"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <section className="security-section">
        <label className="security-row">
          <b>隐藏通知内容</b>
          <input
            type="checkbox"
            checked={!previews || !!minutes}
            disabled={!!minutes}
            onChange={(e) => show(!e.target.checked)}
          />
        </label>
        <p>开启后，桌面通知仅显示未读数量。启用应用锁时始终隐藏正文。</p>
      </section>
      <section className="security-section">
        <label className="security-row">
          <b>自动锁定</b>
          <Select
            value={minutes}
            onChange={(e) => {
              setMinutes(Number(e.target.value));
              newPin("");
              repeat("");
              note("");
            }}
          >
            {[0, 1, 5, 15, 30].map((m) => (
              <option key={m} value={m}>
                {m ? "闲置 " + m + " 分钟" : "关闭"}
              </option>
            ))}
          </Select>
        </label>
        <p>
          启用后，启动或闲置超时需要输入
          PIN。后台继续接收消息。本地数据库仍为明文。
        </p>
        {!!info.minutes && (
          <Input
            aria-label="当前 PIN"
            type="password"
            inputMode="numeric"
            maxLength={12}
            autoComplete="off"
            required={changing}
            value={current}
            placeholder="更改应用锁时输入当前 PIN"
            onChange={(e) => oldPin(e.target.value)}
          />
        )}
        {!!minutes && (
          <div className="grid grid-cols-2 gap-2">
            <Input
              aria-label="新 PIN"
              type="password"
              inputMode="numeric"
              maxLength={12}
              autoComplete="new-password"
              required={!info.minutes}
              value={pin}
              placeholder={
                info.minutes ? "新 PIN（可选）" : "6 至 12 位数字 PIN"
              }
              onChange={(e) => newPin(e.target.value)}
            />
            <Input
              aria-label="重复 PIN"
              type="password"
              inputMode="numeric"
              maxLength={12}
              autoComplete="new-password"
              required={!!pin}
              value={confirm}
              placeholder="再次输入 PIN"
              onChange={(e) => repeat(e.target.value)}
            />
          </div>
        )}
      </section>
      <section className="security-section">
        <label className="security-row">
          <b>聊天记录保留</b>
          <Select
            value={days}
            onChange={(e) => {
              setDays(Number(e.target.value));
              agree(false);
              note("");
            }}
          >
            {[0, 7, 30, 90, 365].map((d) => (
              <option key={d} value={d}>
                {d ? d + " 天" : "永久"}
              </option>
            ))}
          </Select>
        </label>
        <p>
          每次启动时清理过期消息及其收藏和附件记录，保留磁盘上的文件。可在备份页立即清理。
        </p>
        {shorter && (
          <label className="security-accept">
            <input
              type="checkbox"
              checked={consent}
              onChange={(e) => agree(e.target.checked)}
            />
            我了解过期记录将被删除
          </label>
        )}
      </section>
      {status && <p role="status">{status}</p>}
      <div className="flex justify-end gap-2">
        {!!info.minutes && (
          <Button
            type="button"
            variant="outline"
            onClick={() => void checkLock(false, true)}
          >
            <LockKeyhole />
            立即锁定
          </Button>
        )}
        <Button type="submit" disabled={busy || (shorter && !consent)}>
          保存隐私设置
        </Button>
      </div>
    </form>
  );
}

const stages = {
  backup: "正在备份",
  safety: "正在另存当前数据",
  restore: "正在恢复",
};

function Backups({ info }: { info: SecurityInfo }) {
  const mode = useSession((s) => s.mode);
  const [status, note] = useState("");
  const [busy, wait] = useState(false);
  const [action, ask] = useState<"restore" | "expire">();
  const [progress, report] = useState<ArchiveProgress>();

  async function run(kind: "restore" | "backup" | "expire") {
    let unlisten: (() => void) | undefined;
    wait(true);
    note("");
    ask(undefined);
    try {
      if (kind === "expire") {
        const n = await settingsApi.expireHistory();
        note("已清理 " + n + " 条过期记录");
        if (n) await Promise.all([reloadHistory(), refreshMarks()]);
      } else {
        unlisten = await desktopEvents.archive(({ payload }) =>
          report(payload),
        );
        const path = await settingsApi.archive({
          restore: kind === "restore",
        });
        if (!path) return;
        note(
          (kind === "restore"
            ? "恢复完成，原数据已自动备份至 "
            : "备份已保存至 ") + path,
        );
        if (kind === "restore")
          await Promise.all([reloadHistory(), refreshMarks()]);
      }
    } catch (e) {
      note(String(e));
    } finally {
      unlisten?.();
      report(undefined);
      wait(false);
    }
  }
  const disabled = !!mode || busy;
  return (
    <div className="security-body">
      <section className="security-section">
        <h3>
          <KeyRound />
          受保护的本地备份
        </h3>
        <p>
          包含聊天、群组、联系人、收藏、附件记录、消息置顶、提醒和待办。原文件、草稿、待发任务、常用语、密钥、信任列表和设置不备份。
        </p>
        <p>
          限本机当前 {isMac ? "macOS 账户（钥匙串）" : "Windows 账户"}
          和本次安装恢复。请使用新文件名，新备份需要 uTalk 1.8.0 或更高版本。
        </p>
        {mode && (
          <p className="security-note">
            请先断开连接，再进行备份、恢复或清理。
          </p>
        )}
        <div className="flex flex-wrap gap-2">
          <Button disabled={disabled} onClick={() => run("backup")}>
            <Download />
            创建备份
          </Button>
          <Button
            disabled={disabled}
            variant="outline"
            onClick={() => ask("restore")}
          >
            <History />
            恢复备份
          </Button>
        </div>
        {progress && (
          <div role="status" className="grid gap-1">
            <div className="security-row">
              <span>{stages[progress.stage]}</span>
              <span>{progress.percent}%</span>
            </div>
            <progress
              className="w-full h-1.5"
              aria-label={stages[progress.stage]}
              max={100}
              value={progress.percent}
            />
          </div>
        )}
      </section>
      <section className="security-section">
        <div className="security-row">
          <b>清理过期记录</b>
          <Button
            variant="outline"
            disabled={disabled || !info.days}
            onClick={() => ask("expire")}
          >
            立即清理
          </Button>
        </div>
        <p>
          {info.days
            ? "仅保留最近 " + info.days + " 天的记录，保留磁盘文件。"
            : "当前永久保留，可在隐私页修改保留时间。"}
        </p>
      </section>
      {action && (
        <div className="security-confirm">
          <p>
            {action === "restore"
              ? "先在备份旁另存当前数据，再替换聊天、群组和联系人，撤销所有 MCP 会话授权。常用语和设置保留。1.7.0 之前的旧版备份不含消息置顶、提醒和待办，恢复后这三项会清空。已到期的提醒不会再次通知。"
              : "过期消息和收藏将被删除，建议先备份。"}
          </p>
          <Button variant="outline" onClick={() => ask(undefined)}>
            取消
          </Button>
          <Button onClick={() => run(action)}>
            {action === "restore" ? "确认并选择备份" : "确认清理"}
          </Button>
        </div>
      )}
      {status && (
        <p role="status" className="wrap-anywhere">
          {status}
        </p>
      )}
    </div>
  );
}

const tabs = [
  { name: "设备", icon: ShieldCheck },
  { name: "隐私", icon: LockKeyhole },
  { name: "备份", icon: Archive },
];
export function Security({ back }: { back: () => void }) {
  const [tab, select] = useState(0);
  const info = useSecurity((s) => s.info);
  return (
    <SettingsPage title="安全与隐私" back={back} className="security-dialog">
      <div className="security-tabs">
        {tabs.map(({ name, icon: Icon }, i) => (
          <button key={name} aria-pressed={i === tab} onClick={() => select(i)}>
            <Icon />
            {name}
          </button>
        ))}
      </div>
      {!info ? (
        <p>请在桌面应用中管理安全设置。</p>
      ) : tab === 1 ? (
        <Privacy info={info} />
      ) : tab === 2 ? (
        <Backups info={info} />
      ) : (
        <div className="security-body">
          <Fingerprint label="我的设备指纹" value={info.fingerprint} />
          <DeviceList devices={info.policy.trusted} />
          <DeviceList devices={info.policy.blocked} blocked />
          <p className="security-note">
            新版单聊使用端到端加密。旧客户端仍使用明文，群聊未提供端到端加密。
          </p>
        </div>
      )}
    </SettingsPage>
  );
}
