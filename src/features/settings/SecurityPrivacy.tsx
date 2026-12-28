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
