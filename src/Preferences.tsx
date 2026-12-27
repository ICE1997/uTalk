import { useEffect, useState } from "react";
import { useAppearance, defaults, themes, type Appearance } from "./appearance";
import { OwnCard, Portrait } from "./OwnCard";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import {
  PlugZap,
  ShieldCheck,
  Bell,
  Monitor,
  PanelBottomClose,
  UserRound,
  Palette,
  Sun,
  Moon,
  Laptop,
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
function AppearancePanel() {
  const { value, issue, update } = useAppearance();
  return (
    <section className="look-panel">
      <div className="look-heading">
        <h3>外观与聊天</h3>
        <Button size="sm" variant="ghost" onClick={() => update(defaults)}>
          恢复默认外观
        </Button>
      </div>
      <fieldset>
        <legend>主题</legend>
        <div className="segments">
          {(Object.keys(themes) as Appearance["theme"][]).map((id) => {
            const Icon = id === "system" ? Laptop : id === "dark" ? Moon : Sun;
            return (
              <button
                key={id}
                aria-pressed={id === value.theme}
                onClick={() => update({ theme: id })}
              >
                <Icon />
                {themes[id]}
              </button>
            );
          })}
        </div>
      </fieldset>
      <fieldset>
        <legend>消息字号</legend>
        <div className="segments">
          {[14, 16, 18, 20].map((font) => (
            <button
              key={font}
              aria-pressed={font === value.font}
              onClick={() => update({ font })}
            >
              {font} px
            </button>
          ))}
        </div>
      </fieldset>
      <fieldset>
        <legend>显示密度</legend>
        <div className="segments">
          <button
            aria-pressed={!value.compact}
            onClick={() => update({ compact: false })}
          >
            标准
          </button>
          <button
            aria-pressed={value.compact}
            onClick={() => update({ compact: true })}
          >
            紧凑
          </button>
        </div>
      </fieldset>
      <div className="chat-preview" aria-label="聊天预览">
        <div className="bubble">会议时间确定了吗？</div>
        <div className="bubble">明天上午十点见。</div>
      </div>
      {issue && (
        <p role="alert" className="file-error">
          {issue}
        </p>
      )}
    </section>
  );
}
const categories = [
  ["个人资料", UserRound],
  ["外观与聊天", Palette],
  ["桌面与文件", Monitor],
] as const;

export function Preferences({
  close,
  openNetwork,
  openSecurity,
  openMcp,
}: {
  close: () => void;
  openNetwork: () => void;
  openSecurity: () => void;
  openMcp: () => void;
}) {
  const {
    customNick,
    deviceNick,
    mode,
    bound,
    busy,
    save,
    disconnect,
    waiting,
  } = useSession();
  const [override, setOverride] = useState(customNick);
  const name = override ?? deviceNick;
  const [page, show] = useState(0);
  return (
    <>
      <div className="preferences-menu">
        <DialogHeader>
          <DialogTitle>设置</DialogTitle>
          <DialogDescription className="sr-only">
            个人资料、聊天外观和桌面偏好
          </DialogDescription>
        </DialogHeader>
        <div role="group" aria-label="设置分类">
          {categories.map(([name, Icon], i) => (
            <button
              key={name}
              onClick={() => show(i)}
              aria-pressed={page === i}
            >
              <Icon />
              {name}
            </button>
          ))}
          <button onClick={openNetwork}>
            <Network />
            网络与连接
          </button>
          <button onClick={openSecurity}>
            <ShieldCheck />
            安全与隐私
          </button>
          <button onClick={openMcp}>
            <PlugZap />
            AI 与 MCP
          </button>
        </div>
      </div>
      <div className="preferences-content" key={page}>
        {page === 0 ? (
          <section>
            <h3>个人资料</h3>
            <div className="profile-summary">
              <span className="avatar">
                <Portrait />
              </span>
              <div className="min-w-0">
                <strong className="block truncate">
                  {customNick ?? deviceNick}
                </strong>
                <small>
                  {mode
                    ? "断开后可修改昵称，聊天记录会保留在本机。"
                    : "聊天记录保存在本机。"}
                </small>
              </div>
            </div>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (!mode && !busy && name.trim()) {
                  save(override);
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
                        : (mode === "local" ? "本机测试" : "在线") +
                          " · " +
                          bound}
                    </small>
                  )}
                </div>
                <div className="flex items-center gap-2">
                  <Input
                    id="nick"
                    required
                    maxLength={24}
                    value={name}
                    disabled={!!mode || busy}
                    onChange={(e) => setOverride(e.target.value)}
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
                    <Button type="submit" disabled={busy || !name.trim()}>
                      保存
                    </Button>
                  )}
                </div>
                <div className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
                  <Monitor className="size-3.5 shrink-0" aria-hidden />
                  {override === null ? (
                    <span>当前昵称跟随设备名称</span>
                  ) : (
                    <>
                      <span title={deviceNick} className="truncate">
                        设备名称 · {deviceNick}
                      </span>
                      {!mode && (
                        <button
                          type="button"
                          className="shrink-0 text-primary hover:underline"
                          disabled={busy}
                          onClick={() => setOverride(null)}
                        >
                          使用设备名称
                        </button>
                      )}
                    </>
                  )}
                </div>
              </Field>
            </form>
            <OwnCard />
          </section>
        ) : page === 1 ? (
          <AppearancePanel />
        ) : (
          <section>
            <DesktopOptions />
            <Separator />
            <DownloadFolder />
          </section>
        )}
      </div>
    </>
  );
}
