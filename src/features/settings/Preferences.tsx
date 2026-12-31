import { settingsApi, type Settings } from "@/api/settings";
import { transferApi } from "@/api/transfers";
import type { Limits } from "@/types/transfers";
import { ClassicFaces } from "./ClassicFaces";
import { preloadable } from "@/lib/preload";
import { Suspense, useEffect, useState } from "react";
import { SettingsNavigation, SettingsPage } from "./SettingsPage";
import type { NetworkPage } from "./NetworkPanel";
import {
  useAppearance,
  defaults,
  themes,
  type Appearance,
} from "@/stores/appearance";
import { ProfileSettings, type ProfileDraft } from "./ProfileSettings";
import { isTauri } from "@tauri-apps/api/core";
import { useUpdate } from "@/stores/update";
import { Switch } from "@base-ui/react/switch";
import {
  PlugZap,
  ShieldCheck,
  Bell,
  RefreshCw,
  Monitor,
  PanelBottomClose,
  UserRound,
  Palette,
  Sun,
  Moon,
  Laptop,
  Network,
  FolderDown,
  Inbox,
  ChevronLeft,
  RotateCcw,
  Vibrate,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogClose,
  DialogTitle,
} from "@/components/ui/dialog";
import { Separator } from "@/components/ui/separator";
import { useSession } from "@/stores/session";
import { isMac, tray } from "@/lib/platform";

const NetworkPanel = preloadable(
  async () => (await import("./NetworkPanel")).NetworkPanel,
);
const Security = preloadable(async () => (await import("./Security")).Security);
const McpPanel = preloadable(
  async () => (await import("@/features/mcp/McpPanel")).default,
);

const options = [
  {
    id: "notifications",
    icon: Bell,
    name: "新消息通知",
    hint: "",
  },
  {
    id: "acceptShake",
    icon: Vibrate,
    name: "接受振屏",
    hint: "",
  },
  {
    id: "closeToTray",
    icon: PanelBottomClose,
    name: `关闭窗口时最小化到${tray}`,
    hint: isMac ? "从菜单栏图标退出" : "右键托盘图标退出",
  },
  {
    id: "autostart",
    icon: Monitor,
    name: "开机自启动",
    hint: "自动上线在网络设置中开启",
  },
  {
    id: "checkUpdates",
    icon: RefreshCw,
    name: "自动检查更新",
    hint: "",
  },
] as const;
type Option = (typeof options)[number]["id"];

function DesktopOptions() {
  const [settings, setSettings] = useState<Settings>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    settingsApi
      .desktop()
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
      setSettings(await settingsApi.saveDesktop({ setting, enabled }));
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
              : settings || error
                ? ""
                : "读取中…"}
        </small>
      </div>
      {options.map(({ id, icon: Icon, name, hint }) => {
        const unavailable =
          (id === "notifications" || id === "closeToTray") &&
          settings?.trayAvailable === false;
        return (
          <div key={id} className="preference">
            <Icon aria-hidden />
            <div>
              <label htmlFor={id}>{name}</label>
              {hint && <p id={id + "-hint"}>{hint}</p>}
            </div>
            <Switch.Root
              id={id}
              aria-label={name}
              aria-describedby={hint ? id + "-hint" : undefined}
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
        <p role="status">{tray}不可用，关闭窗口即退出</p>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

function UpdateRow() {
  const {
    current,
    version,
    checked,
    checking,
    percent,
    error,
    check,
    install,
  } = useUpdate();
  const busy = checking || percent !== null;
  return (
    <section className="desktop-options" aria-label="版本">
      <div className="preference">
        <RefreshCw aria-hidden />
        <div>
          <span className="preference-name">
            uTalk{current ? " " + current : ""}
          </span>
          <small className="preference-value" aria-live="polite">
            {percent !== null
              ? "正在下载 " + percent + "%"
              : error ||
                (checking
                  ? "检查中…"
                  : version
                    ? "可更新到 " + version
                    : checked
                      ? "已是最新"
                      : "")}
          </small>
        </div>
        {version ? (
          <Button size="sm" disabled={busy} onClick={() => void install()}>
            更新
          </Button>
        ) : (
          <Button
            size="sm"
            variant="outline"
            disabled={busy || !isTauri()}
            onClick={() => void check()}
          >
            检查更新
          </Button>
        )}
      </div>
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
    <section className="desktop-options" aria-labelledby="receive-heading">
      <h3 id="receive-heading">文件接收</h3>
      <div className="preference">
        <FolderDown aria-hidden />
        <div>
          <span className="preference-name">接收目录</span>
          <small className="preference-value" title={directory}>
            {directory}
          </small>
        </div>
        <div className="flex gap-1.5">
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
            更改
          </Button>
        </div>
      </div>
      <ActiveSend />
      {error && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
/** 内网通「允许对方主动发送」: pushed files land in the receive directory. */
function ActiveSend() {
  const [limits, setLimits] = useState<Limits>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    transferApi
      .limits()
      .then((value) => {
        if (alive) setLimits(value);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, []);
  async function change(activeSend: boolean) {
    if (!limits || pending) return;
    setPending(true);
    setError("");
    try {
      setLimits(
        await transferApi.setLimits({ limits: { ...limits, activeSend } }),
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <div className="preference">
        <Inbox aria-hidden />
        <label htmlFor="active-send">允许对方主动发送</label>
        <Switch.Root
          id="active-send"
          aria-label="允许对方主动发送"
          checked={!!limits?.activeSend}
          disabled={!limits || pending}
          onCheckedChange={(v) => void change(v)}
          className="setting-switch"
        >
          <Switch.Thumb />
        </Switch.Root>
      </div>
      {error && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
    </>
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
        <ClassicFaces />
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
  addContact,
  locate,
}: {
  addContact: boolean;
  locate: (key: string, id: number) => void;
}) {
  const [draft, setDraft] = useState<ProfileDraft>({});
  const [page, show] = useState<Category>(addContact ? "network" : "profile");
  const [networkPage, openNetwork] = useState<NetworkPage>(
    addContact ? "addresses" : "network",
  );
  const [home, setHome] = useState<Category>("profile");
  const [pending, setPending] = useState(false);

  function choose(category: Category) {
    if (category === "network") openNetwork("network");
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
      <div className="preferences-menu" data-tauri-drag-region>
        <DialogTitle className="sr-only">设置</DialogTitle>
        <DialogDescription className="sr-only">
          个人资料、外观、桌面、网络、安全和 MCP
        </DialogDescription>
        <DialogClose className="settings-back" disabled={pending}>
          <ChevronLeft aria-hidden />
          返回会话
        </DialogClose>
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
          <ProfileSettings draft={draft} change={setDraft} />
        ) : page === "appearance" ? (
          <AppearancePanel />
        ) : page === "desktop" ? (
          <SettingsPage title="桌面与文件">
            <DesktopOptions />
            <UpdateRow />
            <Separator />
            <DownloadFolder />
          </SettingsPage>
        ) : page === "network" ? (
          <NetworkPanel page={networkPage} open={openNetwork} back={back} />
        ) : page === "security" ? (
          <Security back={back} />
        ) : (
          <McpPanel back={back} locate={locate} />
        )}
      </Suspense>
    </SettingsNavigation.Provider>
  );
}
