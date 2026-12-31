import { transferApi } from "@/api/transfers";
import { groupApi } from "@/api/groups";
import { useState } from "react";
import { Megaphone, UsersRound, FilePlus2, FolderUp, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";
import type { Contact } from "@/types/session";
import { canFiles, takesFolders } from "@/stores/session";
import { destination } from "@/lib/recipientDelivery";
import type { Seat } from "@/types/rooms";
import { waitingForOwner } from "@/lib/rooms";
import { formatSize } from "@/lib/fileSize";
import type { PickedFile } from "@/types/transfers";
import { BatchResults, useBatchDelivery } from "./BatchDelivery";
import { RoomRecipients } from "./RoomRecipients";
import { useRoomRecipients } from "./roomContacts";

type FormProps = {
  batch?: boolean;
  scope?: Seat;
  seat?: Seat;
  close: () => void;
  open?: (key: string) => void;
};

export function RoomForm({
  batch = false,
  seat,
  scope,
  close,
  open,
}: FormProps) {
  // 编辑期间保留群快照，由后端用版本号校验并发更改。
  const [base] = useState(seat);
  const selection = useRoomRecipients({ batch, base, scope });
  const {
    mode,
    creating,
    ids,
    chosen,
    native,
    memberIds,
    incompatible,
    duplicate,
    invalid,
  } = selection;
  const [token] = useState(
    () => seat?.room.id ?? crypto.randomUUID().replaceAll("-", ""),
  );
  const [name, setName] = useState(seat?.room.name || "");
  const [text, setText] = useState(seat?.room.announcement || "");
  const [files, setFiles] = useState<PickedFile[]>([]);
  const [asPictures, setPictures] = useState(false);
  const pictures = files.filter(
    (f) =>
      !f.items &&
      f.size <= 16 * 1024 * 1024 &&
      /\.(png|jpe?g|webp)$/i.test(f.name),
  );
  const [review, setReview] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { send, results } = useBatchDelivery();
  // Design: 新建群聊 is one step; batch sends and edits keep a review.
  const direct = creating && !batch;
  const id = creating && native ? "nwt:" + token : token;
  const textOnlyWithFiles =
    files.length > 0 &&
    chosen.some((x) => x.p && !canFiles(x.p) && !destination(x.p, true));

  const noFolders =
    files.some((f) => f.items) && chosen.some((x) => x.p && !takesFolders(x.p));

  const blockedFiles =
    !!scope &&
    (!files.length || scope.state !== "active" || waitingForOwner(scope));
  const emptyContent = batch ? !text.trim() && !files.length : !name.trim();
  const disabled =
    busy ||
    invalid ||
    incompatible ||
    duplicate ||
    textOnlyWithFiles ||
    noFolders ||
    (!mode && (!batch || !!scope)) ||
    (!ids.length && !base) ||
    blockedFiles ||
    emptyContent;

  async function choose() {
    setError("");
    setBusy(true);
    try {
      const picked = await transferApi.choose();
      if (picked.length) {
        setFiles(picked);
        setPictures(false);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function chooseFolder() {
    setError("");
    setBusy(true);
    try {
      const picked = await transferApi.chooseFiles({ folder: true });
      const fresh = picked.filter(
        (p) => !files.some((f) => f.token === p.token),
      );
      if (files.length + fresh.length > 32) setError("每批最多 32 个附件");
      else setFiles([...files, ...fresh]);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function submit() {
    setError("");
    if (disabled || !memberIds.every((id): id is string => !!id)) return;
    if (!review && !direct) {
      setReview(true);
      return;
    }
    setBusy(true);
    try {
      if (batch) {
        const selected = chosen.map(({ p }) => p);
        if (selected.every((p): p is Contact => !!p))
          await send(
            selected,
            text,
            files,
            asPictures ? pictures.map((f) => f.token) : [],
            !!scope,
          );
      } else {
        await groupApi.edit({
          edit: {
            action: "save",
            id,
            name: name.trim(),
            version: base?.room.version ?? 0,
            members: memberIds,
            announcement: text.trim(),
          },
        });
        close();
        open?.("room:" + id);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const title = scope
    ? "分别发送文件"
    : batch
      ? "群发消息"
      : base
        ? "管理群聊"
        : "新建群聊";

  function description() {
    if (results.length) return "进度在各单聊中查看";
    if (scope) return "分别发送到单聊，不发到群里";
    if (batch) return "分别发送到单聊，收件人互不可见";
    if (native) return "内网通群 · 不加密";
    if (direct) return "含群主最多 32 人";
    return "uTalk 群 · 含群主最多 32 人";
  }

  function submitLabel() {
    if (busy) return "处理中…";
    if (direct) return "创建 · " + (ids.length + 1) + " 人";
    if (!review) return "下一步";
    if (batch) return "确认群发";
    return base ? "保存更改" : "创建并邀请";
  }

  const Icon = batch ? Megaphone : UsersRound;
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v && !busy) close();
      }}
    >
      <DialogContent className="room-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            {!direct && <Icon className="size-5 text-primary" />}
            {results.length ? "群发结果" : review ? "确认" + title : title}
          </DialogTitle>
          <DialogDescription>{description()}</DialogDescription>
        </DialogHeader>
        {results.length ? (
          <BatchResults results={results} />
        ) : (
          <>
            {!review && !batch && (
              <label className="room-name">
                群名称
                <Input
                  autoFocus
                  value={name}
                  maxLength={32}
                  onChange={(e) => setName(e.target.value)}
                />
              </label>
            )}
            <RoomRecipients
              selection={selection}
              review={review}
              files={!!files.length}
              setError={setError}
            />
            {review ? (
              <div className="room-preview">
                {!batch && <strong>{name}</strong>}
                <p>{text || (!batch ? "暂无公告" : "")}</p>
                {files.map((f) => (
                  <small key={f.token}>
                    {f.name} · {f.items ? f.items + " 项 · " : ""}
                    {formatSize(f.size)}
                    {asPictures && pictures.includes(f) && " · 图片"}
                  </small>
                ))}
              </div>
            ) : (
              <>
                <Textarea
                  rows={2}
                  className="room-text"
                  value={text}
                  maxLength={batch ? 4096 : 240}
                  placeholder={
                    batch ? "群发文字（可只发文件）" : "群公告（可选）"
                  }
                  aria-label={batch ? "群发文字" : "群公告"}
                  onChange={(e) => setText(e.target.value)}
                />
                {batch && (
                  <div className="file-picks">
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={choose}
                    >
                      <FilePlus2 />
                      选择群发文件
                    </Button>
                    {!scope && (
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={busy}
                        onClick={chooseFolder}
                      >
                        <FolderUp />
                        文件夹
                      </Button>
                    )}
                    {!scope && pictures.length > 0 && (
                      <label className="flex items-center gap-1 text-sm">
                        <input
                          type="checkbox"
                          checked={asPictures}
                          onChange={(e) => setPictures(e.target.checked)}
                        />
                        作为图片发送（{pictures.length}）
                      </label>
                    )}
                    {files.map((f) => (
                      <button
                        key={f.token}
                        onClick={() => setFiles(files.filter((v) => v !== f))}
                      >
                        {f.name}
                        <X />
                      </button>
                    ))}
                  </div>
                )}
              </>
            )}
          </>
        )}
        {textOnlyWithFiles && !results.length && (
          <p role="alert" className="file-error">
            部分联系人不支持文件，移除文件或取消选择
          </p>
        )}
        {noFolders && !results.length && (
          <p role="alert" className="file-error">
            部分联系人不能接收文件夹，移除文件夹或取消选择
          </p>
        )}
        {incompatible && (
          <p role="alert" className="file-error">
            部分 uTalk 成员不支持互通群，需升级并开启兼容模式
          </p>
        )}
        {duplicate && !incompatible && (
          <p role="alert" className="file-error">
            所选成员的设备编号重复
          </p>
        )}
        {invalid && !results.length && (
          <p className="file-error">有联系人已离线，重新选择</p>
        )}
        {error && (
          <p role="alert" className="file-error">
            {error}
          </p>
        )}
        <DialogFooter>
          {!results.length && (
            <Button
              variant="outline"
              disabled={busy}
              onClick={review ? () => setReview(false) : close}
            >
              {review ? "上一步" : "取消"}
            </Button>
          )}
          {results.length ? (
            <Button onClick={close}>完成</Button>
          ) : (
            <Button disabled={disabled} onClick={submit}>
              {submitLabel()}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
