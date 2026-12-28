import { useState } from "react";
import { ShieldCheck, LockKeyhole, Archive } from "lucide-react";
import { SettingsPage } from "./SettingsPage";
import { useSecurity } from "@/stores/privacy";
import { Fingerprint } from "@/components/shared/DeviceBadge";

import { DeviceList } from "./TrustedDevices";
import { Privacy } from "./SecurityPrivacy";
import { Backups } from "./SecurityBackups";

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
