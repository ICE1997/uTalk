import { useEffect, useState, type ReactNode } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import { PlugZap, RefreshCw, Search, ShieldCheck } from "lucide-react";
import { mcpApi } from "@/api/mcp";
import type { Status } from "@/types/mcp";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { SettingsPage } from "@/features/settings/SettingsPage";
import { useExpiryClock } from "./mcpDates";
import { ClientConfig, codexToml } from "./ClientConfig";
import { GrantEditor } from "./GrantEditor";
import { ConfigurationCheck } from "./ConfigurationCheck";
import { McpClients, type ClientAction } from "./McpClients";
import { McpAudit } from "./McpAudit";
import McpSends from "./McpSends";
import "@/styles/features/mcp.css";

type View =
  | { page: "main" }
  | ClientAction
  | { page: "copy"; config: string; name: string };

function Confirmation({
  children,
  busy,
  cancel,
  submit,
  label,
}: {
  children: ReactNode;
  busy: boolean;
  cancel: () => void;
  submit: () => void;
  label: string;
}) {
  return (
    <>
      <div className="mcp-warning">{children}</div>
      <div className="mcp-actions">
        <Button variant="outline" disabled={busy} onClick={cancel}>
          取消
        </Button>
        <Button variant="destructive" disabled={busy} onClick={submit}>
          {label}
        </Button>
      </div>
    </>
  );
}

const tabs = ["授权客户端", "调用记录", "消息定位", "配置检查"];

export default function McpPanel({
  back,
  locate,
}: {
  back: () => void;
  locate: (key: string, id: number) => void;
}) {
  const [status, setStatus] = useState<Status>();
  const now = useExpiryClock(status?.clients.map((c) => c.expires_at) ?? []);
  const [view, navigate] = useState<View>({ page: "main" });
  const [tab, select] = useState(0);
  const [reference, setReference] = useState("");
  const [busy, wait] = useState(false);
  const [error, fail] = useState("");
  const [note, notify] = useState("");
  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    wait(true);
    void mcpApi
      .status()
      .then((s) => {
        if (alive) setStatus(s);
      })
      .catch((e) => {
        if (alive) fail(String(e));
      })
      .finally(() => {
        if (alive) wait(false);
      });
    return () => {
      alive = false;
    };
  }, []);
  function go(next: View = { page: "main" }, message = "") {
    fail("");
    notify(message);
    navigate(next);
  }
  async function run(work: () => Promise<void>) {
    if (busy) return;
    wait(true);
    fail("");
    notify("");
    try {
      await work();
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  async function refresh() {
    setStatus(await mcpApi.status());
  }
  function copyConfig(codex: boolean) {
    if (view.page !== "copy") return;
    void run(async () => {
      const payload = codex ? codexToml(view.config) : view.config;
      try {
        await navigator.clipboard.writeText(payload);
      } catch {
        throw Error("复制失败，请检查剪贴板权限后重试。");
      }
      go(
        undefined,
        codex
          ? "Codex 配置已复制，请粘贴到个人 ~/.codex/config.toml，已有同名段时请替换。"
          : "JSON 配置已复制，请粘贴到受信任的客户端并妥善保管。",
      );
    });
  }
  async function commit(
    request: Promise<{ config: string | null }>,
    name: string,
  ) {
    const { config } = await request;
    if (config) go({ page: "copy", name, config });
    else go(undefined, "授权已更新");
    await refresh();
  }
  const main = view.page === "main";
  const title = main
    ? "AI 与 MCP"
    : view.page === "edit"
      ? view.client
        ? "编辑授权"
        : "新增客户端"
      : view.page === "copy"
        ? "客户端配置"
        : view.page === "reset"
          ? "重置密钥"
          : "撤销授权";
  return (
    <SettingsPage
      title={title}
      className="mcp-dialog"
      back={main ? back : () => go()}
      backLabel={main ? "返回设置" : "返回 MCP 设置"}
      busy={busy}
      actions={
        main &&
        isTauri() && (
          <Button
            variant="ghost"
            size="icon-sm"
            title="刷新"
            disabled={busy}
            aria-label="刷新 MCP 状态"
            onClick={() => void run(refresh)}
          >
            <RefreshCw />
          </Button>
        )
      }
    >
      {!isTauri() ? (
        <p>请在桌面应用中管理 MCP。</p>
      ) : !status ? (
        !error && <p role="status">正在读取服务状态…</p>
      ) : view.page === "edit" ? (
        <GrantEditor
          client={view.client}
          clients={status.clients}
          busy={busy}
          save={(grant) =>
            void run(() => commit(mcpApi.grant(grant), grant.name))
          }
          cancel={() => go()}
        />
      ) : view.page === "copy" ? (
        <ClientConfig
          name={view.name}
          busy={busy}
          copyConfig={copyConfig}
          cancel={() => go()}
        />
      ) : view.page === "reset" || view.page === "revoke" ? (
        <Confirmation
          busy={busy}
          cancel={() => go()}
          label={view.page === "reset" ? "确认重置" : "确认撤销"}
          submit={() =>
            void run(async () => {
              if (view.page === "reset")
                await commit(
                  mcpApi.reset({ id: view.client.id }),
                  view.client.name,
                );
              else {
                await mcpApi.revoke({ id: view.client.id });
                go(undefined, "授权已撤销");
                await refresh();
              }
            })
          }
        >
          {view.page === "reset" ? (
            <>
              「{view.client.name}
              」的旧密钥将立即失效。请使用新配置，授权范围和有效期保持不变。
            </>
          ) : (
            <>
              撤销后「{view.client.name}
              」无法继续查询。已提供给客户端的内容无法收回。
            </>
          )}
        </Confirmation>
      ) : (
        <>
          <div className="mcp-service">
            <PlugZap size={22} />
            <div>
              <label htmlFor="mcp-switch">本机 MCP 服务</label>
              <p>
                {status.enabled
                  ? "已开启 · 按需连接，锁定后暂停"
                  : "已关闭 · 暂停所有客户端访问"}
              </p>
            </div>
            <Switch.Root
              className="setting-switch"
              id="mcp-switch"
              aria-label="本机 MCP 服务"
              checked={status.enabled}
              disabled={busy || (!status.available && !status.enabled)}
              onCheckedChange={(enabled) =>
                void run(async () => {
                  await mcpApi.toggle({ enabled });
                  await refresh();
                })
              }
            >
              <Switch.Thumb />
            </Switch.Root>
          </div>
          {!status.available && (
            <p role="alert" className="mcp-warning">
              找不到可用的 MCP 程序。请检查安装路径 <code>{status.path}</code>。
            </p>
          )}
          {status.warning && (
            <p className="mcp-warning" role="alert">
              {status.warning}
            </p>
          )}
          <div className="mcp-privacy">
            <ShieldCheck size={17} />
            <p>新客户端默认只读。查询结果可能发送给云端模型。</p>
          </div>
          <div className="security-tabs" role="group" aria-label="MCP 管理">
            {tabs.map((label, i) => (
              <button
                key={label}
                disabled={busy}
                aria-pressed={tab === i}
                onClick={() => {
                  select(i);
                  go();
                }}
              >
                {label}
              </button>
            ))}
          </div>
          {tab === 0 ? (
            <McpClients status={status} now={now} busy={busy} go={go} />
          ) : tab === 1 ? (
            <>
              <McpSends />
              <McpAudit status={status} />
            </>
          ) : tab === 3 ? (
            <ConfigurationCheck status={status} now={now} />
          ) : (
            <form
              className="mcp-lookup"
              onSubmit={(e) => {
                e.preventDefault();
                if (!reference.trim()) return;
                void run(async () => {
                  const { key, id } = await mcpApi.locate({
                    reference: reference.trim(),
                  });
                  locate(key, id);
                });
              }}
            >
              <label>
                消息引用
                <Input
                  required
                  maxLength={512}
                  placeholder="粘贴 MCP 查询结果中的 reference"
                  value={reference}
                  onChange={(e) => {
                    fail("");
                    setReference(e.target.value);
                  }}
                />
              </label>
              <Button type="submit" disabled={busy || !reference.trim()}>
                <Search />
                定位原消息
              </Button>
            </form>
          )}
        </>
      )}
      {error && (
        <p className="file-error wrap-anywhere" role="alert">
          {error}
        </p>
      )}
      {note && (
        <p className="mcp-ready" role="status">
          {note}
        </p>
      )}
    </SettingsPage>
  );
}
