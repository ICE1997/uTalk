import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import {
  ShieldCheck,
  Bell,
  Monitor,
  PanelBottomClose,
  ChevronRight,
  Network,
  FolderDown,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import { useSession } from "./session";

const options = [
  {
    id: "notifications",
    icon: Bell,
    name: "新消息通知",
    hint: "窗口在后台时提醒，默认仅显示未读总数。",
  },
  {
    id: "closeToTray",
    icon: PanelBottomClose,
    name: "关闭窗口时最小化到托盘",
    hint: "继续接收消息，右键托盘图标可退出。",
  },
  {
    id: "autostart",
    icon: Monitor,
    name: "开机自启动",
    hint: "登录 Windows 后打开 uTalk。自动上线需单独开启。",
  },
] as const;
type Option = (typeof options)[number]["id"];
type Settings = Record<Option, boolean> & {
  trayAvailable: boolean;
  moved: boolean;
};

function DesktopOptions() {
  const [settings, setSettings] = useState<Settings>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    invoke<Settings>("desktop_settings")
      .then((data) => {
        if (alive) setSettings(data);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, []);
  async function change(setting: Option, enabled: boolean) {
    if (!settings || pending) return;
    setPending(true);
    setError("");
    try {
      setSettings(
        await invoke<Settings>("set_desktop_setting", { setting, enabled }),
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <section className="desktop-options" aria-labelledby="desktop-heading">
      <div className="flex items-center justify-between">
        <h3 id="desktop-heading">桌面偏好</h3>
        <small aria-live="polite">
          {!isTauri()
            ? "仅桌面端可用"
            : pending
              ? "保存中…"
              : settings
                ? "更改即时生效"
                : error
                  ? ""
                  : "读取中…"}
        </small>
      </div>
      {options.map(({ id, icon: Icon, name, hint }) => {
        const unavailable =
          id !== "autostart" && settings?.trayAvailable === false;
        return (
          <div key={id} className="preference">
            <Icon aria-hidden />
            <div>
              <label htmlFor={id}>{name}</label>
              <p id={id + "-hint"}>
                {id === "autostart" && settings?.moved
                  ? "启动项指向旧路径。关闭后重新开启可更新。"
                  : hint}
              </p>
            </div>
            <Switch.Root
              id={id}
              aria-label={name}
              aria-describedby={id + "-hint"}
              checked={!unavailable && !!settings?.[id]}
              disabled={!settings || pending || unavailable}
              onCheckedChange={(v) => void change(id, v)}
              className="setting-switch"
            >
              <Switch.Thumb />
            </Switch.Root>
          </div>
        );
      })}
      {settings?.trayAvailable === false && (
        <p role="status">系统托盘不可用，关闭窗口将直接退出。</p>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

function DownloadFolder() {
  const directory = useSession((s) => s.directory);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  async function update(action: "choose" | "reset") {
    setError("");
    setPending(true);
    try {
      await useSession.getState().setDirectory(action);
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <section className="download-setting">
      <div className="flex items-center gap-2">
        <FolderDown className="size-4 text-primary" />
        <strong className="mr-auto">文件接收目录</strong>
        <Button
          size="sm"
          variant="ghost"
          disabled={pending || !isTauri()}
          onClick={() => update("reset")}
        >
          恢复默认
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={pending || !isTauri()}
          onClick={() => update("choose")}
        >
          更改目录
        </Button>
      </div>
      <p className="hint wrap-anywhere mt-1" title={directory}>
        {directory}
      </p>
      {error && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
export function Preferences({
  close,
  openNetwork,
  openSecurity,
}: {
  close: () => void;
  openNetwork: () => void;
  openSecurity: () => void;
}) {
  const { nick, mode, bound, busy, save, disconnect, waiting, network } =
    useSession();
  const [name, setName] = useState(nick);
  return (
    <>
      <DialogHeader>
        <DialogTitle>设置</DialogTitle>
        <DialogDescription>
          {mode
            ? "断开后可修改昵称，聊天记录会保留在本机。"
            : "新版单聊支持加密，旧客户端使用明文。聊天记录保存在本机。"}
        </DialogDescription>
      </DialogHeader>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!mode && name.trim()) {
            save(name.trim());
            close();
          }
        }}
      >
        <Field>
          <div className="flex items-center justify-between gap-2">
            <FieldLabel htmlFor="nick">显示昵称</FieldLabel>
            {mode && (
              <small className="truncate">
                <i data-active={!waiting} />
                {waiting
                  ? "等待重连"
                  : (mode === "local" ? "本机测试" : "在线") + " · " + bound}
              </small>
            )}
          </div>
          <div className="flex items-center gap-2">
            <Input
              id="nick"
              required
              maxLength={24}
              value={name}
              disabled={!!mode}
              onChange={(e) => setName(e.target.value)}
            />
            {mode ? (
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={async (event) => {
                  event.preventDefault();
                  await disconnect();
                  close();
                }}
              >
                断开连接
              </Button>
            ) : (
              <Button type="submit" disabled={!name.trim()}>
                保存
              </Button>
            )}
          </div>
        </Field>
      </form>
      <Separator />
      <button
        className="network-link"
        onClick={openSecurity}
        aria-label="安全与隐私"
      >
        <span>
          <ShieldCheck />
          安全与隐私
        </span>
        <span>
          设备、应用锁与备份
          <ChevronRight />
        </span>
      </button>
      <DesktopOptions />
      <DownloadFolder />
      <button className="network-link" onClick={openNetwork}>
        <span>
          <Network />
          网络与连接
        </span>
        <span>
          {network?.prefs.autoConnect ? "启动时上线" : "手动上线"}
          <ChevronRight />
        </span>
      </button>
    </>
  );
}
