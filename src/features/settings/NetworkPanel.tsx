import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Select } from "@/components/ui/select";
import { SettingsPage } from "./SettingsPage";
import type { NetworkPrefs } from "@/types/session";
import { useSession } from "@/stores/session";
import { NetworkAddresses } from "./NetworkAddresses";
import { Directory } from "@/features/contacts/Directory";
import "@/styles/features/network.css";

import { titles, type NetworkPage } from "./networkPages";
import {
  ConnectionStatus,
  NetworkHome,
  ProtocolOptions,
  RefreshAdapters,
} from "./NetworkHome";
import { NetworkLogs } from "./NetworkLogs";
export type { NetworkControls, NetworkPage } from "./networkPages";

export function NetworkPanel({
  page,
  open,
  back,
}: {
  page: NetworkPage;
  open: (value: NetworkPage) => void;
  back: () => void;
}) {
  const [ip, setIp] = useState("");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const [loading, setLoading] = useState(isTauri());
  const { inspect, configure } = useSession.getState();
  const network = useSession((s) => s.network);
  const mode = useSession((s) => s.mode);
  const bound = useSession((s) => s.bound);
  const waiting = useSession((s) => s.waiting);
  const busy = useSession((s) => s.busy);
  const sessionError = useSession((s) => s.error);
  const disabled = pending || busy || loading || !network;
  const prefs = network?.prefs;
  const adapters = network?.interfaces ?? [];
  const home = page === "network";
  const advanced = page === "advanced";
  function feedback(message: string, failed = false) {
    setNotice(failed ? "" : message);
    setError(failed ? message : "");
  }
  useEffect(() => {
    feedback("");
  }, [page]);
  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    inspect()
      .catch((e) => {
        if (active) setError(String(e));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [inspect, bound, waiting]);
  async function save(patch: Partial<NetworkPrefs>, message = "已保存") {
    if (!prefs || disabled) return false;
    setPending(true);
    setError("");
    setNotice("");
    try {
      await configure({ ...prefs, ...patch });
      setNotice(message);
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setPending(false);
    }
  }

  async function reload() {
    setLoading(true);
    setError("");
    setNotice("");
    try {
      await inspect();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  const refreshButton = (
    <RefreshAdapters
      loading={loading}
      disabled={!isTauri() || pending || busy || loading}
      reload={reload}
    />
  );
  const issue =
    error || (home || advanced || page === "addresses" ? sessionError : "");
  return (
    <SettingsPage
      title={titles[page]}
      back={home ? back : () => open("network")}
      backLabel={home ? "返回设置" : "返回网络与连接"}
      busy={pending}
      className="network-dialog"
      actions={
        notice &&
        !issue && (
          <span role="status" className="truncate text-xs text-primary">
            {notice}
          </span>
        )
      }
    >
      {(home || advanced) && (
        <ConnectionStatus advanced={advanced} disabled={disabled} />
      )}
      {issue && (
        <p className="text-destructive wrap-anywhere" role="alert">
          {issue}
        </p>
      )}
      {home && <NetworkHome disabled={disabled} save={save} open={open} />}
      {advanced && (
        <section className="network-body network-advanced">
          <div className="network-heading">
            <label htmlFor="adapter">通信网卡</label>
            {refreshButton}
          </div>
          <Select
            id="adapter"
            disabled={disabled || mode === "lan"}
            value={prefs?.adapter ?? ""}
            onChange={(e) => void save({ adapter: e.target.value })}
          >
            <option value="">自动（所有网卡）</option>
            {prefs?.adapter &&
              !adapters.some((i) => i.id === prefs.adapter) && (
                <option value={prefs.adapter}>已选网卡暂不可用</option>
              )}
            {adapters
              .filter((a, i) => adapters.findIndex((v) => v.id === a.id) === i)
              .map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name} · {a.ip}
                </option>
              ))}
          </Select>

          <ProtocolOptions disabled={disabled || mode === "lan"} save={save} />
          <Directory
            disabled={disabled}
            pending={setPending}
            finish={feedback}
          />
        </section>
      )}
      {page === "addresses" && (
        <NetworkAddresses
          disabled={disabled}
          save={save}
          ip={ip}
          setIp={setIp}
          feedback={feedback}
        />
      )}
      {page === "logs" && (
        <NetworkLogs
          refreshing={loading || pending || busy}
          refreshButton={refreshButton}
        />
      )}
      {!isTauri() && <p className="hint">请在桌面端管理网络设置。</p>}
    </SettingsPage>
  );
}
