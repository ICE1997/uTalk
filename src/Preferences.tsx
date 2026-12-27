import { lazy, Suspense, useEffect, useState } from "react";
import { SettingsNavigation, SettingsPage } from "./SettingsPage";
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
  Settings2,
  RotateCcw,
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

const NetworkPanel = lazy(async () => ({
  default: (await import("./NetworkPanel")).NetworkPanel,
}));
const Security = lazy(async () => ({
  default: (await import("./Security")).Security,
}));
const McpPanel = lazy(() => import("./McpPanel"));

const options = [
  {
    id: "notifications",
    icon: Bell,
    name: "新消息通知",
    hint: "后台提醒，默认只显示未读数。",
  },
  {
    id: "closeToTray",
    icon: PanelBottomClose,
    name: "关闭窗口时最小化到托盘",
    hint: "后台收信，右键托盘图标可退出。",
  },
  {
    id: "autostart",
    icon: Monitor,
    name: "开机自启动",
    hint: "自动上线需在网络设置中开启。",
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
                  ? "启动路径已变，请关闭后重新开启。"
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
    <SettingsPage
      title="外观与聊天"
      actions={
        <Button size="sm" variant="ghost" onClick={() => update(defaults)}>
          <RotateCcw />
          恢复默认外观
        </Button>
      }
    >
      <section className="look-panel">
        <fieldset>
          <legend>主题</legend>
          <div className="segments">
            {(Object.keys(themes) as Appearance["theme"][]).map((id) => {
              const Icon =
                id === "system" ? Laptop : id === "dark" ? Moon : Sun;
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
    </SettingsPage>
  );
}
const categories = {
  profile: ["个人资料", UserRound],
  appearance: ["外观与聊天", Palette],
  desktop: ["桌面与文件", Monitor],
  network: ["网络与连接", Network],
  security: ["安全与隐私", ShieldCheck],
  mcp: ["AI 与 MCP", PlugZap],
} as const;

type Category = keyof typeof categories;

export function Preferences({
  close,
  addContact,
  locate,
}: {
  close: () => void;
  addContact: boolean;
  locate: (key: string, id: number) => void;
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
  const [page, show] = useState<Category>(addContact ? "network" : "profile");
  const [home, setHome] = useState<Category>("profile");
  const [pending, setPending] = useState(false);

  function choose(category: Category) {
    if (
      category === "profile" ||
      category === "appearance" ||
      category === "desktop"
    ) {
      setHome(category);
    }
    show(category);
  }
  const back = () => show(home);
  return (
    <SettingsNavigation.Provider value={setPending}>
      <div className="preferences-menu">
        <DialogHeader>
          <DialogTitle>
            <Settings2 aria-hidden />
            设置
          </DialogTitle>
          <DialogDescription className="sr-only">
            个人资料、外观、桌面、网络、安全和 MCP
          </DialogDescription>
        </DialogHeader>
        <div role="group" aria-label="设置分类">
          {(Object.keys(categories) as Category[]).map((key) => {
            const [label, Icon] = categories[key];
            return (
              <button
                key={key}
                onClick={() => choose(key)}
                disabled={pending}
                aria-pressed={page === key}
              >
                <Icon aria-hidden />
                {label}
              </button>
            );
          })}
        </div>
      </div>
      <Suspense
        fallback={
          <SettingsPage title={categories[page][0]}>
            <span role="status">加载中…</span>
          </SettingsPage>
        }
      >
        {page === "profile" ? (
          <SettingsPage title="个人资料">
            <section className="profile-panel">
              <div className="profile-summary">
                <span className="avatar">
                  <Portrait />
                </span>
                <div className="min-w-0">
                  <strong className="block truncate">
                    {customNick ?? deviceNick}
                  </strong>
                  {mode && <small>断开连接后可修改昵称。</small>}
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
          </SettingsPage>
        ) : page === "appearance" ? (
          <AppearancePanel />
        ) : page === "desktop" ? (
          <SettingsPage title="桌面与文件">
            <DesktopOptions />
            <Separator />
            <DownloadFolder />
          </SettingsPage>
        ) : page === "network" ? (
          <NetworkPanel
            initial={addContact ? "addresses" : "network"}
            back={back}
          />
        ) : page === "security" ? (
          <Security back={back} />
        ) : (
          <McpPanel back={back} locate={locate} />
        )}
      </Suspense>
    </SettingsNavigation.Provider>
  );
}
