import {
  useState,
  useEffect,
  useEffectEvent,
  useRef,
  type ReactNode,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  ChevronDown,
  FileText,
  Folder,
  FolderUp,
  Paperclip,
  Scissors,
  Send,
  Files,
} from "lucide-react";
import RichText, { type EditorControl } from "./RichText";
import {
  useDrafts,
  plain,
  blocksOf,
  type Media,
  type Choice,
  type Block,
} from "@/stores/drafts";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { MemberPicker } from "@/features/groups/RoomActions";
import { target, mentionsFor, utalkNodes } from "@/features/groups/rooms";
import { Phrases } from "./Phrases";
import { OfflineFiles } from "./OfflineFiles";
import { Emoji } from "./Emoji";
import { formatSize } from "@/features/transfers/Transfers";
import type { Contact } from "@/types/session";
import {
  useSession,
  displayName,
  canFiles,
  canFolders,
  peerInfo,
} from "@/stores/session";

const limit = 16 * 1024 * 1024;

async function png(file: File): Promise<Media> {
  if (file.size > limit) throw Error("粘贴图片不能超过 16 MB");
  const img = await createImageBitmap(file);
  try {
    if (
      img.width > 16384 ||
      img.height > 16384 ||
      img.width * img.height > 32_000_000
    )
      throw Error("图片尺寸过大，请裁剪后重试");
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const ctx = c.getContext("2d");
    if (!ctx) throw Error("无法处理剪贴板图片");
    ctx.drawImage(img, 0, 0);
    const blob = await new Promise<Blob>((resolve, reject) =>
      c.toBlob(
        (b) => (b ? resolve(b) : reject(Error("图片转换失败"))),
        "image/png",
      ),
    );
    if (blob.size > limit) throw Error("转换后的图片超过 16 MB，请裁剪后重试");
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(Error("无法读取图片"));
      reader.readAsDataURL(blob);
    });
    return {
      kind: "image",
      name: file.name || "剪贴板图片.png",
      url,
      size: blob.size,
    };
  } finally {
    img.close();
  }
}

const hotkey = "utalk.sendKey";
const pending = new Set<string>();
function wire(
  parts: Block[],
  contact: Contact,
  individually: boolean,
  automatic: boolean,
) {
  return parts.map((part) => {
    if (part.kind === "text")
      return {
        kind: part.kind,
        text: part.text,
        mentions: contact.seat ? mentionsFor(contact.seat, part.text) : [],
      };
    if (part.kind === "image")
      return { kind: part.kind, data: part.url.split(",")[1] };
    if (individually && !part.picture)
      return { kind: "memberFile", token: part.token, automatic };
    return { kind: part.kind, token: part.token, picture: !!part.picture };
  });
}
function canPicture(item: Choice) {
  return (
    !item.items && item.size <= limit && /\.(png|jpe?g|webp)$/i.test(item.name)
  );
}

export default function Composer({
  contact,
  children,
  canSend,
  submit,
  sending,
  jump,
  offlineFileSlots,
}: {
  contact: Contact;
  children: ReactNode;
  canSend: boolean;
  submit: () => Promise<void>;
  sending: boolean;
  jump: () => void;
  offlineFileSlots?: number;
}) {
  const editor = useRef<EditorControl>(null);
  const key = contact.key;
  const draft = useDrafts((s) => s.entries[key]);
  const parts = blocksOf(draft);
  const media = parts.filter((p): p is Media => p.kind !== "text");
  const hasFolder = media.some((p) => p.kind === "file" && p.items);
  const textOnly = !contact.online || !canFiles(contact);
  const folders = canFolders(contact);
  const nativeRoom = !!contact.seat?.native;
  const [ctrl, setCtrl] = useState(
    () => localStorage.getItem(hotkey) === "ctrl",
  );
  const [settings, settingsOpen] = useState(false);
  const [height, resize] = useState(
    () => Number(localStorage.getItem("utalk.composerHeight")) || 0,
  );
  const [revision, reset] = useState(0);
  const [working, lock] = useState(false);
  const busy = working || sending;
  const [error, report] = useState("");
  const [snipping, setSnipping] = useState(false);
  const [confirm, review] = useState<Block[] | null>(null);
  const [individually, setIndividually] = useState(false);
  const preference = "utalk.groupFileMode." + key;
  const [remember, setRemember] = useState(false);
  const [automatic, setAutomatic] = useState(false);
  // Classic's reliable option uses individual plaintext offers. A uTalk
  // member in a mixed room only accepts the group attachment protocol.
  const mixed = useSession((s) => {
    const seat = contact.seat;
    if (!confirm || !seat?.native) return false;
    const nodes = utalkNodes(s.peers);
    return seat.room.members.some(
      (m) => m.joined && m.id !== seat.me && nodes.has(m.id),
    );
  });
  const memberOption =
    nativeRoom &&
    !mixed &&
    confirm?.some((part) => part.kind === "file" && !part.picture);
  const recipient = useRef<Contact | null>(null);
  const [hover, setHover] = useState(false);
  function change(list: Block[]) {
    const store = useDrafts.getState();
    store.update(contact, plain(list), store.entries[key]?.reply, list);
    report("");
  }
  function insert(text: string) {
    editor.current?.insert(text);
  }
  function add(items: Media[]) {
    const all = [...media, ...items];
    if (all.length > 32) throw Error("每批最多 32 个附件");
    if (all.reduce((n, m) => n + (m.url?.length ?? 0), 0) > 64 * 1024 * 1024)
      throw Error("预览和粘贴图片总量过大，请分批发送");
    editor.current?.attach(items);
  }
  async function prepare(action: () => Promise<Media[]>) {
    if (busy || confirm) return;
    lock(true);
    setSnipping(false);
    report("");
    try {
      add(await action());
    } catch (e) {
      report(String(e));
    } finally {
      lock(false);
    }
  }
  function choose(dropToken?: string, folder = false) {
    return prepare(async () => {
      const picked = await invoke<Choice[]>("choose_files", {
        dropToken,
        folder,
      });
      if (picked.some((f) => f.items) && !folders)
        throw Error("当前会话不支持文件夹传输");
      if (picked.some((f) => !f.items) && textOnly)
        throw Error("当前联系人不支持单文件传输");
      let remaining = 32 * 1024 * 1024;
      for (const f of picked) {
        f.kind = "file";
        if (canPicture(f) && f.size <= remaining) {
          try {
            f.url = await invoke<string>("preview_selection", {
              token: f.token,
            });
            remaining -= f.size;
          } catch {
            /* It can still be sent as a file. */
          }
        }
      }
      return picked;
    });
  }
  function paste(images: File[]) {
    if (textOnly) {
      report(
        contact.online
          ? "当前连接仅支持文字，对方未提供文件传输端口。"
          : "离线时不支持粘贴图片。",
      );
      return;
    }
    void prepare(async () => {
      if (images.length + media.length > 32) throw Error("每批最多 32 个附件");
      const list: Media[] = [];
      let bytes = 0;
      for (const file of images) {
        const img = await png(file);
        bytes += img.size;
        if (bytes > 48 * 1024 * 1024)
          throw Error("粘贴图片合计过大，请分批发送");
        list.push(img);
      }
      return list;
    });
  }
  type DragInfo = [[number, number] | null, string | null];
  const drag = useEffectEvent(([position, token]: DragInfo) => {
    const target =
      position &&
      document.elementFromPoint(
        position[0] / window.devicePixelRatio,
        position[1] / window.devicePixelRatio,
      );
    const inside =
      !!target?.closest(".conversation") &&
      !confirm &&
      !busy &&
      !document.querySelector('[role="dialog"]');
    setHover(inside && !token);
    if (inside && token) void choose(token);
  });
  useEffect(() => {
    if ((textOnly && !folders) || !isTauri()) return;
    let alive = true;
    const stop = listen<DragInfo>("utalk-drag", ({ payload }) => {
      if (alive) drag(payload);
    });
    return () => {
      alive = false;
      void stop.then((fn) => fn()).catch(() => {});
    };
  }, [textOnly, folders]);
  async function screenshot() {
    try {
      await invoke("screen_clip");
      setSnipping(true);
      editor.current?.focus();
    } catch (e) {
      useSession.setState({ error: String(e) });
    }
  }

  async function request() {
    if (!canSend || busy || pending.has(key)) return;
    report("");
    if (!media.length) {
      await submit();
      if (!useDrafts.getState().entries[key]) {
        reset((v) => v + 1);
        requestAnimationFrame(() => editor.current?.focus());
      }
      return;
    }
    if (draft?.reply && !draft.text.trim()) {
      report("引用消息时请填写回复文字");
      return;
    }
    if (
      (hasFolder && !folders) ||
      media.some((m) => textOnly && (m.kind === "image" || !m.items))
    ) {
      report("当前连接不支持草稿中的附件，请移除或等待重新连接");
      return;
    }
    const saved = nativeRoom ? localStorage.getItem(preference) : null;
    setIndividually(saved === "direct");
    setRemember(!!saved);
    setAutomatic(false);
    recipient.current = contact;
    review(parts.filter((p) => p.kind !== "text" || p.text.trim()));
  }
  async function send() {
    if (!confirm || busy || !canSend || pending.has(key)) return;
    const current = useSession.getState().peers[key];
    const before = recipient.current;
    if (
      !current?.online ||
      current.changed ||
      !before ||
      before.addr !== current.addr ||
      before.nwt_uid !== current.nwt_uid ||
      before.fingerprint !== current.fingerprint ||
      before.node !== current.node ||
      before.seat?.room.version !== current.seat?.room.version ||
      useDrafts.getState().entries[key] !== draft
    ) {
      review(null);
      report("会话已变化，请重新确认");
      return;
    }
    pending.add(key);
    lock(true);
    report("");
    try {
      const result = await invoke<{ submitted: number; error?: string }>(
        "send_composition",
        {
          draft: {
            peer: peerInfo(contact),
            key,
            room: target(contact.seat),
            parts: wire(
              confirm,
              contact,
              !!memberOption && individually,
              automatic,
            ),
            reply: draft?.reply?.id,
          },
        },
      );
      if (result.submitted > 0) {
        if (
          memberOption &&
          confirm
            .slice(0, result.submitted)
            .some((p) => p.kind === "file" && !p.picture)
        ) {
          try {
            if (remember)
              localStorage.setItem(
                preference,
                individually ? "direct" : "card",
              );
            else localStorage.removeItem(preference);
          } catch {
            /* A preference failure must not resubmit the batch. */
          }
        }
        const left = confirm.slice(result.submitted);
        const store = useDrafts.getState();
        if (store.entries[key] === draft) {
          const replied = confirm
            .slice(0, result.submitted)
            .some((p) => p.kind === "text");
          store.update(
            contact,
            plain(left),
            replied ? undefined : draft?.reply,
            left,
          );
        }
        review(null);
        reset((v) => v + 1);
        jump();
      }
      if (result.error)
        report(
          "已提交 " +
            result.submitted +
            " 项，剩余内容仍在草稿中。" +
            result.error,
        );
    } catch (e) {
      report(String(e));
    } finally {
      pending.delete(key);
      lock(false);
    }
  }

  return (
    <footer
      className="composer"
      style={
        height
          ? ({ "--composer-height": height + "px" } as React.CSSProperties)
          : undefined
      }
    >
      <button
        className="composer-grip"
        aria-label="调整输入框高度"
        title="上下拖动调整输入框高度，双击恢复自动高度"
        onDoubleClick={() => {
          resize(0);
          localStorage.removeItem("utalk.composerHeight");
        }}
        onPointerDown={(event) => {
          const node = event.currentTarget;
          node.setPointerCapture(event.pointerId);
          const y = event.clientY;
          const h = node
            .parentElement!.querySelector(".rich-editor")!
            .getBoundingClientRect().height;
          node.onpointermove = (e) =>
            resize(
              Math.max(52, Math.min(innerHeight * 0.4, h + y - e.clientY)),
            );
          node.onlostpointercapture = () => {
            node.onpointermove = null;
            localStorage.setItem(
              "utalk.composerHeight",
              String(
                node.parentElement?.querySelector(".rich-editor")
                  ?.clientHeight ?? 0,
              ),
            );
          };
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowUp" || event.key === "ArrowDown") {
            event.preventDefault();
            resize((v) =>
              Math.max(
                52,
                Math.min(
                  innerHeight * 0.4,
                  (v || 76) + (event.key === "ArrowUp" ? 16 : -16),
                ),
              ),
            );
          }
        }}
      />
      {hover && (
        <div className="file-drop">
          <Files />
          <strong>松开以添加文件{folders && "或文件夹"}</strong>
          <span>发送给 {displayName(contact)} · 确认后发送</span>
        </div>
      )}
      {children}
      {!!draft?.missing && (
        <p className="hint">
          重启后需重新添加 {draft.missing} 个附件，文字已保留。
        </p>
      )}
      {error && !confirm && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
      <div className="file-tools">
        {contact.seat && <MemberPicker seat={contact.seat} insert={insert} />}
        <Phrases insert={insert} disabled={busy} />
        <Emoji
          sticker={
            textOnly
              ? undefined
              : (url) =>
                  void prepare(async () => [
                    {
                      kind: "image",
                      name: "自定义表情.png",
                      url,
                      size: atob(url.split(",")[1]).length,
                    },
                  ])
          }
          insert={insert}
          legacy={
            contact.online && !contact.native_chat && contact.charset === "Gbk"
          }
        />
        {offlineFileSlots !== undefined && (
          <OfflineFiles
            person={contact}
            slots={offlineFileSlots}
            disabled={busy}
            jump={jump}
          />
        )}
        {!textOnly && (
          <Button
            size="icon"
            variant="ghost"
            title="选择文件，可多选或拖入聊天窗口"
            aria-label="选择文件"
            disabled={busy}
            onClick={() => choose()}
          >
            <Paperclip />
          </Button>
        )}
        {folders && (
          <Button
            size="icon"
            variant="ghost"
            title="选择文件夹，也可以拖入聊天窗口"
            aria-label="选择文件夹"
            disabled={busy}
            onClick={() => choose(undefined, true)}
          >
            <FolderUp />
          </Button>
        )}
        {!textOnly && (
          <Button
            size="icon"
            variant="ghost"
            title="截图后按 Ctrl + V 粘贴"
            aria-label="截图"
            disabled={busy}
            onClick={screenshot}
          >
            <Scissors />
          </Button>
        )}
      </div>
      <RichText
        key={revision}
        ref={editor}
        initial={parts}
        locked={busy}
        seat={contact.seat}
        ctrl={ctrl}
        change={change}
        paste={paste}
        submit={() => void request()}
      />
      <div className="compose-toolbar">
        <small className={snipping ? "clip-hint" : ""} aria-live="polite">
          {snipping
            ? "截图后按 Ctrl + V 粘贴"
            : (contact.online && textOnly ? "原生文字 · " : "") +
              (ctrl
                ? "Ctrl + Enter 发送 · Enter 换行"
                : "Enter 发送 · Shift + Enter 换行")}
        </small>
        <section className="compose-send">
          <Button disabled={!canSend || busy} onClick={request}>
            <Send />
            发送
          </Button>
          <Button
            aria-label="发送快捷键"
            aria-expanded={settings}
            onClick={() => settingsOpen(!settings)}
          >
            <ChevronDown />
          </Button>
          {settings && (
            <div
              className="send-options"
              onBlur={(e) => {
                if (!e.currentTarget.contains(e.relatedTarget))
                  settingsOpen(false);
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape") settingsOpen(false);
              }}
            >
              {[false, true].map((v) => (
                <button
                  key={String(v)}
                  autoFocus={ctrl === v}
                  aria-pressed={ctrl === v}
                  onClick={() => {
                    localStorage.setItem(hotkey, v ? "ctrl" : "enter");
                    setCtrl(v);
                    settingsOpen(false);
                    editor.current?.focus();
                  }}
                >
                  {v ? "Ctrl + Enter 发送" : "Enter 发送"}
                </button>
              ))}
            </div>
          )}
        </section>
      </div>
      <Dialog
        open={!!confirm}
        onOpenChange={(v) => {
          if (!v && !busy) {
            review(null);
            report("");
          }
        }}
      >
        {confirm && (
          <DialogContent className="batch-dialog">
            <DialogHeader>
              <DialogTitle>
                {confirm.length > 1
                  ? "按顺序发送"
                  : hasFolder
                    ? "发送文件夹"
                    : confirm[0].kind === "image"
                      ? "发送图片"
                      : "发送文件"}
              </DialogTitle>
              <DialogDescription className="truncate">
                发送给 {displayName(contact)} · {media.length} 个附件 ·{" "}
                {formatSize(media.reduce((n, p) => n + p.size, 0))}
              </DialogDescription>
              {hasFolder && (
                <p className="hint">
                  将发送文件夹内的全部内容，包括隐藏文件和子目录。
                  {!contact.fingerprint && "内网通原生传输为明文。"}
                </p>
              )}
              {contact.seat && !memberOption && (
                <p className="hint">
                  仅向当前在线且支持接收的群成员发送，离线成员不会补发。
                </p>
              )}
              {memberOption && (
                <div className="rounded-md border px-3 py-2 text-left">
                  <label className="flex items-center gap-2 text-sm font-medium">
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={individually}
                      onChange={(e) => {
                        setIndividually(e.target.checked);
                        setAutomatic(false);
                      }}
                    />
                    可靠传输 · 逐人发送文件和文件夹，支持经典版续传
                  </label>
                  <p className="hint mt-1">
                    {individually
                      ? "成员在单聊接收，邀请无法撤回。文字和图片仍发到群里。默认仅发给在线成员。"
                      : "发送群文件卡片，离线成员不会自动补发。经典版重试可能从头下载。"}
                  </p>
                  {individually && (
                    <label className="mt-2 flex items-center gap-2 text-sm">
                      <input
                        type="checkbox"
                        disabled={busy}
                        checked={automatic}
                        onChange={(e) => setAutomatic(e.target.checked)}
                      />
                      仅本次，24 小时内自动补发给离线或断线成员
                    </label>
                  )}
                  <label className="mt-2 flex items-center gap-2 text-sm">
                    <input
                      type="checkbox"
                      disabled={busy}
                      checked={remember}
                      onChange={(e) => setRemember(e.target.checked)}
                    />
                    记住本群发送方式
                  </label>
                </div>
              )}
              {media.some((p) => p.kind === "image") &&
                !nativeRoom &&
                !contact.native_file_port &&
                !contact.clipboard && (
                  <p className="hint">
                    这张图片将作为 PNG 文件发送，对方接收后即可查看。
                  </p>
                )}
              {confirm.length > 1 && (
                <p className="hint">
                  {nativeRoom
                    ? "连续的文字和图片合成群图文，每条最多 16 张图片。文件和文件夹单独发送。"
                    : !contact.seat &&
                        contact.native_chat &&
                        contact.native_file_port &&
                        !contact.fingerprint
                      ? "连续的文字和图片合成单聊图文，每条最多 16 张图片，可一起撤回。文件和文件夹单独发送。"
                      : "按下列顺序提交，文件的接收时间由对方决定。"}
                </p>
              )}
            </DialogHeader>
            <div className="draft-list compose-review">
              {confirm.map((item, i) =>
                item.kind === "text" ? (
                  <p key={i}>{item.text}</p>
                ) : (
                  <div key={i} className="file-top">
                    {item.url ? (
                      <img
                        className="review-image"
                        src={item.url}
                        alt="图片预览"
                      />
                    ) : (
                      <span className="file-icon">
                        {item.kind === "file" && item.items ? (
                          <Folder />
                        ) : (
                          <FileText />
                        )}
                      </span>
                    )}
                    <div className="min-w-0 flex-1">
                      <strong className="block wrap-anywhere">
                        {item.name}
                      </strong>
                      <small>
                        {item.kind === "file" && item.items
                          ? "文件夹 · " + item.items + " 项 · "
                          : ""}
                        {formatSize(item.size)}
                      </small>
                    </div>
                    {item.kind === "file" && canPicture(item) && !!item.url && (
                      <label className="flex items-center gap-1 text-xs">
                        <input
                          type="checkbox"
                          checked={!!item.picture}
                          disabled={busy}
                          onChange={(event) =>
                            review(
                              confirm.map((p, index) =>
                                index === i
                                  ? { ...item, picture: event.target.checked }
                                  : p,
                              ),
                            )
                          }
                        />
                        作为图片
                      </label>
                    )}
                  </div>
                ),
              )}
            </div>
            {error && (
              <p role="alert" className="file-error">
                {error}
              </p>
            )}
            <DialogFooter>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => {
                  review(null);
                  report("");
                }}
              >
                返回编辑
              </Button>
              <Button disabled={busy || !canSend} onClick={send}>
                <Send />
                {busy ? "发送中…" : "确认发送"}
              </Button>
            </DialogFooter>
          </DialogContent>
        )}
      </Dialog>
    </footer>
  );
}
