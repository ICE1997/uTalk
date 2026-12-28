import { settingsApi } from "@/api/settings";
import { desktopEvents, type ArchiveProgress } from "@/api/events";
import { useState } from "react";
import { Download, History, KeyRound } from "lucide-react";
import { Button } from "@/components/ui/button";
import { type SecurityInfo } from "@/stores/privacy";
import { useSession, reloadHistory } from "@/stores/session";
import { refreshMarks } from "@/stores/personal";
import { isMac } from "@/lib/platform";

const stages = {
  backup: "正在备份",
  safety: "正在另存当前数据",
  restore: "正在恢复",
};

export function Backups({ info }: { info: SecurityInfo }) {
  const mode = useSession((s) => s.mode);
  const [status, note] = useState("");
  const [busy, wait] = useState(false);
  const [action, ask] = useState<"restore" | "expire">();
  const [progress, report] = useState<ArchiveProgress>();

  async function run(kind: "restore" | "backup" | "expire") {
    let unlisten: (() => void) | undefined;
    wait(true);
    note("");
    ask(undefined);
    try {
      if (kind === "expire") {
        const n = await settingsApi.expireHistory();
        note("已清理 " + n + " 条过期记录");
        if (n) await Promise.all([reloadHistory(), refreshMarks()]);
      } else {
        unlisten = await desktopEvents.archive(({ payload }) =>
          report(payload),
        );
        const path = await settingsApi.archive({
          restore: kind === "restore",
        });
        if (!path) return;
        note(
          (kind === "restore"
            ? "恢复完成，原数据已自动备份至 "
            : "备份已保存至 ") + path,
        );
        if (kind === "restore")
          await Promise.all([reloadHistory(), refreshMarks()]);
      }
    } catch (e) {
      note(String(e));
    } finally {
      unlisten?.();
      report(undefined);
      wait(false);
    }
  }
  const disabled = !!mode || busy;
  return (
    <div className="security-body">
      <section className="security-section">
        <h3>
          <KeyRound />
          受保护的本地备份
        </h3>
        <p>
          包含聊天、群组、联系人、收藏、附件记录、消息置顶、提醒和待办。原文件、草稿、待发任务、常用语、密钥、信任列表和设置不备份。
        </p>
        <p>
          限本机当前 {isMac ? "macOS 账户（钥匙串）" : "Windows 账户"}
          和本次安装恢复。请使用新文件名，新备份需要 uTalk 1.8.0 或更高版本。
        </p>
        {mode && (
          <p className="security-note">
            请先断开连接，再进行备份、恢复或清理。
          </p>
        )}
        <div className="flex flex-wrap gap-2">
          <Button disabled={disabled} onClick={() => run("backup")}>
            <Download />
            创建备份
          </Button>
          <Button
            disabled={disabled}
            variant="outline"
            onClick={() => ask("restore")}
          >
            <History />
            恢复备份
          </Button>
        </div>
        {progress && (
          <div role="status" className="grid gap-1">
            <div className="security-row">
              <span>{stages[progress.stage]}</span>
              <span>{progress.percent}%</span>
            </div>
            <progress
              className="w-full h-1.5"
              aria-label={stages[progress.stage]}
              max={100}
              value={progress.percent}
            />
          </div>
        )}
      </section>
      <section className="security-section">
        <div className="security-row">
          <b>清理过期记录</b>
          <Button
            variant="outline"
            disabled={disabled || !info.days}
            onClick={() => ask("expire")}
          >
            立即清理
          </Button>
        </div>
        <p>
          {info.days
            ? "仅保留最近 " + info.days + " 天的记录，保留磁盘文件。"
            : "当前永久保留，可在隐私页修改保留时间。"}
        </p>
      </section>
      {action && (
        <div className="security-confirm">
          <p>
            {action === "restore"
              ? "先在备份旁另存当前数据，再替换聊天、群组和联系人，撤销所有 MCP 会话授权。常用语和设置保留。1.7.0 之前的旧版备份不含消息置顶、提醒和待办，恢复后这三项会清空。已到期的提醒不会再次通知。"
              : "过期消息和收藏将被删除，建议先备份。"}
          </p>
          <Button variant="outline" onClick={() => ask(undefined)}>
            取消
          </Button>
          <Button onClick={() => run(action)}>
            {action === "restore" ? "确认并选择备份" : "确认清理"}
          </Button>
        </div>
      )}
      {status && (
        <p role="status" className="wrap-anywhere">
          {status}
        </p>
      )}
    </div>
  );
}
