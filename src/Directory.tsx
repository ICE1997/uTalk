import { useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FileUp } from "lucide-react";
import { Button } from "@/components/ui/button";
import { refreshDirectory, reloadHistory, useSession } from "./session";
import { previewList, readList } from "./contactList";

export function Directory({
  disabled,
  pending,
  finish,
}: {
  disabled: boolean;
  pending: (active: boolean) => void;
  finish: (message: string, failed?: boolean) => void;
}) {
  const [text, setText] = useState("");
  const [confirm, setConfirm] = useState(false);
  const mode = useSession((s) => s.mode);
  const count = useSession(
    (s) => Object.values(s.peers).filter((p) => p.remembered).length,
  );
  const { cards, error } = useMemo(() => previewList(text), [text]);
  function update(input: string) {
    setText(input);
    setConfirm(false);
    finish("");
  }
  async function load(file: File) {
    pending(true);
    update("");
    try {
      update(await readList(file));
    } catch (e) {
      finish(String(e), true);
    } finally {
      pending(false);
    }
  }
  async function apply(clear: boolean) {
    pending(true);
    finish("");
    try {
      if (clear) {
        const deleted = await invoke<number>("clear_nwt");
        await reloadHistory();
        finish("已清除 " + deleted + " 条通讯录记录");
      } else {
        const changed = await invoke<number>("import_nwt", { cards });
        await refreshDirectory();
        finish(
          "已更新 " +
            changed +
            " 人，保留已有资料 " +
            (cards.length - changed) +
            " 人",
        );
      }
      setText("");
      setConfirm(false);
    } catch (e) {
      finish(String(e), true);
    } finally {
      pending(false);
    }
  }
  return (
    <div className="directory">
      <div className="network-heading">
        <label htmlFor="nwt-list">导入内网通联系人</label>
        <label className="directory-file">
          <FileUp className="size-4" /> 选择文件
          <input
            className="sr-only"
            type="file"
            disabled={disabled}
            aria-label="选择通讯录文件"
            accept=".csv,.txt,.tsv"
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) void load(file);
            }}
          />
        </label>
      </div>
      <p className="hint">
        粘贴表格或选择 CSV、TSV 文件。每行填 IP、姓名和可选的部门，最多三级，用
        / 分隔。
      </p>
      <textarea
        id="nwt-list"
        rows={3}
        value={text}
        disabled={disabled}
        spellCheck={false}
        onChange={(e) => update(e.target.value)}
        placeholder={"IP,姓名,部门\n192.168.1.25,陈晓,总部/研发/平台"}
      />
      {error && (
        <p role="alert" className="text-destructive text-sm">
          {error}
        </p>
      )}
      {cards.length > 0 && (
        <div className="directory-preview" aria-label="导入预览">
          {cards.slice(0, 4).map((c) => (
            <div key={c.ip}>
              <strong className="truncate" title={c.name}>
                {c.name}
              </strong>
              <span className="truncate" title={c.department}>
                {c.department || "未分组"}
              </span>
              <code>{c.ip}</code>
            </div>
          ))}
          {cards.length > 4 && <p>显示前 4 人，共 {cards.length} 人</p>}
        </div>
      )}
      <p className="hint">
        仅保存到本机，按 IP
        补充缺失的资料。导入不会发送消息或上线通知。跨网段请另加定向地址。
      </p>
      <div className="mt-3 flex items-center justify-between">
        <small>已保存 {count} 人</small>
        <Button
          disabled={!cards.length || disabled}
          onClick={() => void apply(false)}
        >
          {cards.length ? "确认导入 " + cards.length + " 人" : "确认导入"}
        </Button>
      </div>
      {count > 0 && (
        <div className="directory-clear">
          {confirm ? (
            <>
              <p>清除本机内网通通讯录？聊天记录、备注和手动分组会保留。</p>
              <div className="mt-2 flex gap-2 justify-end">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={disabled}
                  onClick={() => setConfirm(false)}
                >
                  取消
                </Button>
                <Button
                  size="sm"
                  variant="destructive"
                  disabled={disabled || !!mode}
                  onClick={() => void apply(true)}
                >
                  确认清除
                </Button>
              </div>
            </>
          ) : (
            <button
              disabled={!!mode || disabled}
              onClick={() => setConfirm(true)}
            >
              {mode ? "断开连接后可清除本机通讯录" : "清除本机内网通通讯录"}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
