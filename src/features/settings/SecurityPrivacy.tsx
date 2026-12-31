import { settingsApi } from "@/api/settings";
import { Select } from "@/components/ui/select";
import { useState } from "react";
import { LockKeyhole } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { checkLock, useSecurity, type SecurityInfo } from "@/stores/privacy";

export function Privacy({ info }: { info: SecurityInfo }) {
  const [minutes, setMinutes] = useState(info.minutes);
  const [days, setDays] = useState(info.days);
  const [previews, show] = useState(info.previews);
  const [current, oldPin] = useState("");
  const [pin, newPin] = useState("");
  const [confirm, repeat] = useState("");
  const [consent, agree] = useState(false);
  const [busy, wait] = useState(false);
  const [status, note] = useState("");
  const [lockStatus, lockNote] = useState("");
  const changing = minutes !== info.minutes || !!pin;
  // A shorter retention deletes history, so it waits for consent.
  const shortens = (d: number) => d > 0 && (!info.days || d < info.days);
  const shorter = shortens(days);
  // Previews and retention need no PIN and apply at once, against the saved
  // lock settings, like the other settings pages.
  async function apply(change: { days?: number; previews?: boolean }) {
    note("");
    try {
      const updated = await settingsApi.privacy({
        minutes: info.minutes,
        days: change.days ?? info.days,
        previews: change.previews ?? info.previews,
        current: "",
        pin: "",
      });
      useSecurity.setState({ info: updated });
      show(updated.previews);
      setDays(updated.days);
      agree(false);
    } catch (e) {
      note(String(e));
      show(info.previews);
      setDays(info.days);
    }
  }
  async function save() {
    if (pin !== confirm) {
      lockNote("两次 PIN 输入不一致");
      return;
    }
    wait(true);
    lockNote("");
    try {
      const updated = await settingsApi.privacy({
        minutes,
        days: info.days,
        previews: info.previews,
        current,
        pin,
      });
      useSecurity.setState({ info: updated });
      show(updated.previews);
      oldPin("");
      newPin("");
      repeat("");
      lockNote("已保存");
    } catch (e) {
      lockNote(String(e));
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
            onChange={(e) => {
              show(!e.target.checked);
              void apply({ previews: !e.target.checked });
            }}
          />
        </label>
        <p>启用应用锁时始终隐藏</p>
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
              lockNote("");
            }}
          >
            {[0, 1, 5, 15, 30].map((m) => (
              <option key={m} value={m}>
                {m ? "闲置 " + m + " 分钟" : "关闭"}
              </option>
            ))}
          </Select>
        </label>
        {!!info.minutes && (
          <Input
            aria-label="当前 PIN"
            type="password"
            inputMode="numeric"
            maxLength={12}
            autoComplete="off"
            required={changing}
            value={current}
            placeholder="当前 PIN"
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
        {(!!info.minutes || changing) && (
          <div className="flex justify-end gap-2">
            {!!info.minutes && !changing && (
              <Button
                type="button"
                variant="outline"
                onClick={() => void checkLock(false, true)}
              >
                <LockKeyhole />
                立即锁定
              </Button>
            )}
            {changing && (
              <Button type="submit" disabled={busy}>
                保存
              </Button>
            )}
          </div>
        )}
        {lockStatus && <p role="status">{lockStatus}</p>}
      </section>
      <section className="security-section">
        <label className="security-row">
          <b>聊天记录保留</b>
          <Select
            value={days}
            onChange={(e) => {
              const next = Number(e.target.value);
              setDays(next);
              agree(false);
              note("");
              if (!shortens(next)) void apply({ days: next });
            }}
          >
            {[0, 7, 30, 90, 365].map((d) => (
              <option key={d} value={d}>
                {d ? d + " 天" : "永久"}
              </option>
            ))}
          </Select>
        </label>
        <p>启动时清理过期消息和收藏，不删磁盘文件</p>
        {shorter && (
          <label className="security-accept">
            <input
              type="checkbox"
              checked={consent}
              onChange={(e) => {
                agree(e.target.checked);
                if (e.target.checked) void apply({ days });
              }}
            />
            我了解过期记录将被删除
          </label>
        )}
      </section>
      {status && <p role="status">{status}</p>}
    </form>
  );
}
