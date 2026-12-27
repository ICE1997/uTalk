import { Copy, KeyRound } from "lucide-react";
import { Button } from "@/components/ui/button";

// 配置含密钥，仅在复制时转换格式。解析异常可能携带原文，统一替换成固定提示。
export function codexToml(config: string) {
  try {
    const servers = JSON.parse(config).mcpServers;
    const names = Object.keys(servers);
    const key = names[0];
    if (names.length !== 1 || !key || /[^A-Za-z0-9-]/.test(key)) throw Error();
    const { command, args, env } = servers[key];
    const token = env.UTALK_MCP_TOKEN;
    if (
      typeof command !== "string" ||
      !command ||
      !Array.isArray(args) ||
      args.length !== 2 ||
      args[0] !== "--endpoint" ||
      typeof args[1] !== "string" ||
      !/^[0-9a-f]{32}$/.test(args[1]) ||
      typeof token !== "string" ||
      !/^[0-9a-f]{64}$/.test(token)
    )
      throw Error();
    const quote = (s: string) =>
      JSON.stringify(s).replaceAll("\u007f", "\\u007f");
    return [
      "[mcp_servers." + key + "]",
      "command = " + quote(command),
      "args = [" + args.map(quote).join(", ") + "]",
      "env = { UTALK_MCP_TOKEN = " + quote(token) + " }",
      "",
    ].join("\n");
  } catch {
    throw Error("无法生成 Codex 配置，请检查应用版本。");
  }
}

export function ClientConfig({
  name,
  busy,
  cancel,
  copyConfig,
}: {
  name: string;
  busy: boolean;
  cancel: () => void;
  copyConfig: (codex: boolean) => void;
}) {
  return (
    <>
      <div className="mcp-ready">
        <KeyRound size={20} />
        <b>{name} 的配置已生成</b>
        <p>
          配置包含访问密钥，仅可复制一种格式。请只粘贴到受信任的客户端，切勿提交到代码仓库或发给聊天助手。离开后需重置密钥才能重新获取。
        </p>
      </div>
      <p className="mcp-caption">
        使用 Codex 时，请将 TOML 粘贴到个人 <code>~/.codex/config.toml</code>
        。重置密钥后请替换同名配置段。
      </p>
      <div className="mcp-actions mcp-copy">
        <Button variant="outline" disabled={busy} onClick={cancel}>
          暂不复制
        </Button>
        <Button
          variant="outline"
          disabled={busy}
          onClick={() => copyConfig(false)}
        >
          <Copy />
          复制通用 JSON
        </Button>
        <Button disabled={busy} onClick={() => copyConfig(true)}>
          <Copy />
          复制 Codex TOML
        </Button>
      </div>
    </>
  );
}
