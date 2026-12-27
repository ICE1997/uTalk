import { transferApi } from "@/api/transfers";
import { groupApi } from "@/api/groups";
import { Select } from "@/components/ui/select";
import { contactGroup as group } from "@/features/contacts/contactDirectory";
import { useState, useEffect, useRef, type ReactNode } from "react";
import { MessageRetries } from "./RoomTextTasks";
import {
  Megaphone,
  UsersRound,
  UserRoundPlus,
  Check,
  FilePlus2,
  X,
  CircleCheck,
  BellOff,
  LogOut,
  Settings2,
  AtSign,
  Pin,
} from "lucide-react";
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
import type { Contact, Message } from "@/types/session";
import {
  useSession,
  watchNotices,
  displayName,
  displayEndpoint,
  peerInfo,
  canText,
  canFiles,
  inProgress,
} from "@/stores/session";
import type { Seat, Member } from "@/types/rooms";
import {
  connected,
  classicMemberId,
  utalkNodes,
  joined,
  mention,
  groupStatus,
  groupType,
  waitingForOwner,
} from "./rooms";
import {
  formatSize,
  metrics,
  reused,
  estimate,
} from "@/features/transfers/Transfers";
import { useDialogFocus } from "@/hooks/useDialogFocus";
import { TaskControls } from "@/features/transfers/TaskControls";

const live = (peers: Record<string, Contact>) =>
  Object.values(peers).filter(
    (p) => !p.seat && p.online && canText(p) && !p.changed,
  );

const fileMembers = (peers: Record<string, Contact>, seat: Seat) =>
  live(peers).filter(
    (p) =>
      canFiles(p) &&
      joined(seat).some((m) => m.id === classicMemberId(p) && m.id !== seat.me),
  );

type Picked = { token: string; name: string; size: number };
type Report = { sent: number; failures: string[] };
type Tracker = { p: Contact; messages: Message[]; report?: Report };
type FormProps = {
  batch?: boolean;
  scope?: Seat;
  seat?: Seat;
  close: () => void;
  open?: (key: string) => void;
};

export function RoomForm({ batch, seat, scope, close, open }: FormProps) {
  const peers = useSession((s) => s.peers);
  const mode = useSession((s) => s.mode);
  const [base] = useState(seat);
  const prefs = useSession((s) => s.network?.prefs);
  const only = mode === "lan" && !!prefs?.nativeOnly;
  const creating = !batch && !base;
  const allowClassic = mode === "lan" && prefs?.nwt !== false;
  const [token] = useState(
    () => seat?.room.id ?? crypto.randomUUID().replaceAll("-", ""),
  );
  const [name, setName] = useState(seat?.room.name || "");
  const [text, setText] = useState(seat?.room.announcement || "");
  const [files, setFiles] = useState<Picked[]>([]);
  const [ids, setIds] = useState(() =>
    scope
      ? fileMembers(peers, scope)
          .slice(0, 32)
          .map((p) => p.key)
      : (seat?.room.members.filter((m) => m.id !== seat.me).map((m) => m.id) ??
        []),
  );
  const [q, setQuery] = useState("");
  const [category, setCategory] = useState("");
  const [review, setReview] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [results, setResults] = useState<Tracker[]>([]);
  const stop = useRef<(() => void) | undefined>(undefined);
  useEffect(() => () => stop.current?.(), []);
  const recipients = scope
    ? fileMembers(peers, scope)
    : live(peers).filter((p) => {
        if (batch) return true;
        if (base) return base.native ? !!classicMemberId(p) : !!p.node;
        return (!only && !!p.node) || (allowClassic && !!classicMemberId(p));
      });
  // Select contacts by thread so two clients with colliding device numbers
  // cannot silently select each other. Resolve wire IDs only for submission.
  const key = (p: Contact) =>
    batch || creating ? p.key : base?.native ? classicMemberId(p)! : p.node!;
  const groupList = Array.from(new Set(recipients.map(group)));
  const options = recipients.filter(
    (p) =>
      (!category || group(p) === category) &&
      [displayName(p), p.nick, p.addr].some((v) =>
        v.toLowerCase().includes(q.trim().toLowerCase()),
      ),
  );
  const max = batch ? 32 : 31;
  const chosen = ids.map((id) => ({
    id,
    p: recipients.find((p) => key(p) === id),
    m: base?.room.members.find((m) => m.id === id),
  }));
  const native = base
    ? !!base.native
    : creating && (only || chosen.some(({ p }) => p && !p.node));
  const id = creating && native ? "nwt:" + token : token;
  const memberIds = creating
    ? chosen.map(({ p }) => p && (native ? classicMemberId(p) : p.node))
    : ids;
  const incompatible =
    creating && native && chosen.some(({ p }) => p && !classicMemberId(p));
  const duplicate = creating && new Set(memberIds).size !== memberIds.length;
  const textOnlyWithFiles =
    files.length > 0 && chosen.some((x) => x.p && !canFiles(x.p));
  const invalid = chosen.some((x) => !x.p && !x.m);
  const removed =
    base?.room.members.filter((m) => m.id !== base.me && !ids.includes(m.id)) ??
    [];
  const toggle = (id: string) =>
    setIds(ids.includes(id) ? ids.filter((v) => v !== id) : [...ids, id]);
  async function choose() {
    setError("");
    setBusy(true);
    try {
      const picked = await transferApi.choose();
      if (picked.length) setFiles(picked);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  async function submit() {
    setError("");
    if (
      invalid ||
      incompatible ||
      duplicate ||
      !memberIds.every((id): id is string => !!id)
    )
      return;
    if (!review) {
      setReview(true);
      return;
    }
    setBusy(true);
    try {
      if (batch) {
        const tracker: Tracker[] = chosen.map(({ p }) => ({
          p: p!,
          messages: [],
        }));
        const update = () =>
          setResults(tracker.map((t) => ({ ...t, messages: [...t.messages] })));
        stop.current = watchNotices((event) => {
          if (!("key" in event)) return;
          const t = tracker.find((t) => t.p.key === event.key);
          if (!t) return;
          if (event.type === "message") {
            const m = event.message;
            if (
              !m.status ||
              (m.transfer
                ? !files.some((f) => f.name === m.transfer!.file.name)
                : m.text !== text)
            )
              return;
            t.messages.push(m);
          } else if (event.type === "receipt") {
            t.messages = t.messages.map((m) =>
              m.id === event.id
                ? { ...m, status: event.delivered ? "delivered" : "timeout" }
                : m,
            );
          } else if (event.type === "transfer") {
            t.messages = t.messages.map((m) =>
              m.transfer?.uid === event.item.uid
                ? { ...m, transfer: event.item }
                : m,
            );
          } else return;
          if (t.report) update();
        });
        const reports = await groupApi.batch({
          peers: tracker.map((t) => peerInfo(t.p)),
          text,
          tokens: files.map((f) => f.token),
        });
        reports.forEach((r, i) => (tracker[i].report = r));
        update();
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
      stop.current?.();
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
        : "创建群聊";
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
            <Icon className="size-5 text-primary" />
            {results.length ? "群发结果" : review ? "确认" + title : title}
          </DialogTitle>
          <DialogDescription>
            {results.length
              ? "送达以对方回执为准。文件需对方接收，关窗后可在单聊中查看。"
              : scope
                ? "确认后分别发送到单聊。要在群里共享附件，请使用群聊输入框下方的文件按钮。"
                : batch
                  ? "分别发送到单聊，收件人看不到其他人。支持内网通和旧版 uTalk。"
                  : native
                    ? "内网通互通群 · 使用内网通原生协议，群消息未加密。"
                    : creating && allowClassic && !review
                      ? "可同时邀请 uTalk 和内网通联系人，含群主最多 32 人。"
                      : "uTalk 群 · 受邀人确认后加入，含群主最多 32 人。"}
          </DialogDescription>
        </DialogHeader>
        {results.length ? (
          <div className="room-list">
            {results.map(({ p, messages, report }) => {
              const ok = messages.filter((m) =>
                m.transfer
                  ? m.transfer.stage === "completed"
                  : m.status === "delivered",
              ).length;
              const failed =
                messages.filter((m) =>
                  m.transfer
                    ? !inProgress(m.transfer) &&
                      m.transfer.stage !== "completed"
                    : m.status === "timeout",
                ).length + (report?.failures.length ?? 0);
              return (
                <div key={p.key} className="room-row">
                  <span className="mini-face">{displayName(p)[0]}</span>
                  <div className="min-w-0 flex-1">
                    <strong>{displayName(p)}</strong>
                    <small>{displayEndpoint(p)}</small>
                    {report?.failures[0] && <em>{report.failures[0]}</em>}
                  </div>
                  <span>
                    已送达 {ok} /{" "}
                    {(report?.sent ?? 0) + (report?.failures.length ?? 0)}
                    {failed > 0 && <em>失败或未确认 {failed}</em>}
                    {!peers[p.key]?.online && <em>已离线</em>}
                  </span>
                </div>
              );
            })}
          </div>
        ) : (
          <>
            {!review && (
              <>
                {!batch && (
                  <Input
                    autoFocus
                    aria-label="群名称"
                    placeholder="群名称"
                    value={name}
                    maxLength={32}
                    onChange={(e) => setName(e.target.value)}
                  />
                )}
                <div className="room-filter">
                  <Input
                    aria-label="搜索可选联系人"
                    type="search"
                    placeholder="搜索联系人、IP"
                    value={q}
                    onChange={(e) => setQuery(e.target.value)}
                  />
                  <Select
                    aria-label="按分组选择"
                    value={category}
                    onChange={(e) => setCategory(e.target.value)}
                  >
                    <option value="">全部分组</option>
                    {groupList.map((g) => (
                      <option key={g}>{g}</option>
                    ))}
                  </Select>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!options.length}
                    onClick={() => {
                      const list = Array.from(
                        new Set([...ids, ...options.map(key)]),
                      );
                      if (list.length > max)
                        setError("最多选择 " + max + " 人");
                      else {
                        setError("");
                        setIds(list);
                      }
                    }}
                  >
                    全选
                  </Button>
                </div>
                <div className="room-list choose-room">
                  {options.map((p) => (
                    <button
                      key={p.key}
                      className="room-row"
                      aria-pressed={ids.includes(key(p))}
                      disabled={ids.length >= max && !ids.includes(key(p))}
                      onClick={() => toggle(key(p))}
                    >
                      <span className="mini-face">{displayName(p)[0]}</span>
                      <div className="flex-1 min-w-0">
                        <strong className="truncate">{displayName(p)}</strong>
                        <small>
                          {group(p)} · {displayEndpoint(p)}
                        </small>
                      </div>
                      <small>{p.node ? "uTalk" : p.client}</small>
                      <span className="pick-dot">
                        {ids.includes(key(p)) && <Check />}
                      </span>
                    </button>
                  ))}
                  {!options.length && (
                    <p className="room-empty">
                      {!mode
                        ? "请先开始发现或连接本机测试"
                        : batch
                          ? "暂无匹配的在线联系人"
                          : native
                            ? "暂无支持原生群聊的在线设备"
                            : "暂无匹配的在线群聊联系人"}
                    </p>
                  )}
                </div>
              </>
            )}
            <div className="chosen-room">
              <b>
                {batch ? "收件人" : "成员"} {ids.length} / {max}
              </b>
              {chosen.map(({ id, p, m }) => (
                <button
                  type="button"
                  key={id}
                  disabled={review}
                  onClick={() => toggle(id)}
                >
                  {p ? displayName(p) : m?.nick || "已离线"}
                  {review && p
                    ? " · " + p.addr.split(":")[0]
                    : !review && <X />}
                </button>
              ))}
            </div>
            {!!removed.length && (
              <p className="file-error">
                将移除 {removed.map((m) => m.nick).join("、")}
              </p>
            )}
            {review ? (
              <div className="room-preview">
                {!batch && <strong>{name}</strong>}
                <p>{text || (!batch ? "暂无公告" : "")}</p>
                {files.map((f) => (
                  <small key={f.token}>
                    {f.name} · {formatSize(f.size)}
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
                    batch
                      ? "输入群发文字，也可只选择文件"
                      : "群公告（可选，最多 240 字）"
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
            部分联系人未提供文件传输，请移除文件或取消选择该联系人。
          </p>
        )}
        {incompatible && (
          <p role="alert" className="file-error">
            部分 uTalk 成员暂不支持互通群，请升级并开启兼容模式，或取消选择。
          </p>
        )}
        {duplicate && !incompatible && (
          <p role="alert" className="file-error">
            所选成员的设备编号重复，请核对后再邀请。
          </p>
        )}
        {invalid && !results.length && (
          <p className="file-error">有联系人已离线，请重新选择。</p>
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
            <Button
              disabled={
                busy ||
                invalid ||
                incompatible ||
                duplicate ||
                textOnlyWithFiles ||
                !mode ||
                (!ids.length && !base) ||
                (!!scope &&
                  (!files.length ||
                    scope.state !== "active" ||
                    waitingForOwner(scope))) ||
                (batch ? !text.trim() && !files.length : !name.trim())
              }
              onClick={submit}
            >
              {busy
                ? "处理中…"
                : !review
                  ? "下一步"
                  : batch
                    ? "确认群发"
                    : base
                      ? "保存更改"
                      : "创建并邀请"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function GroupButtons({ open }: { open: (key: string) => void }) {
  const [action, setAction] = useState<"batch" | "create" | null>(null);
  return (
    <div className="flex gap-1">
      <Button
        aria-label="群发消息"
        title="群发消息"
        variant="outline"
        size="icon"
        onClick={() => setAction("batch")}
      >
        <Megaphone />
      </Button>
      <Button
        aria-label="创建群聊"
        title="创建群聊"
        size="icon"
        onClick={() => setAction("create")}
      >
        <UserRoundPlus />
      </Button>
      {action && (
        <RoomForm
          batch={action === "batch"}
          close={() => setAction(null)}
          open={open}
        />
      )}
    </div>
  );
}
function MemberList({
  members,
  children,
}: {
  members: Member[];
  children: (member: Member) => ReactNode;
}) {
  const [query, setQuery] = useState("");
  const term = query.trim().toLowerCase();
  const matches = members.filter(
    (m) =>
      m.nick.toLowerCase().includes(term) || m.id.toLowerCase().includes(term),
  );
  return (
    <>
      {!!members.length && (
        <Input
          type="search"
          aria-label="搜索群成员"
          placeholder="搜索昵称或设备编号"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      )}
      <div className="room-list">
        {matches.map(children)}
        {!matches.length && (
          <small className="text-muted-foreground">
            {members.length ? "没有匹配的群成员" : "暂无其他已加入的成员"}
          </small>
        )}
      </div>
    </>
  );
}

export function RoomPanel({ seat, close }: { seat: Seat; close: () => void }) {
  const { room, me, state } = seat;
  const { manage } = useSession.getState();
  const peers = useSession((s) => s.peers);
  const mode = useSession((s) => s.mode);
  const muted = useSession((s) => s.muted);
  const network = useSession((s) => s.network);
  const online = live(peers);
  const memberPeer = (id: string) =>
    online.find((p) =>
      seat.native ? classicMemberId(p) === id : p.node === id,
    );
  const [batch, setBatch] = useState(false);
  const owner = me === room.owner;
  const key = "room:" + room.id;
  const [edit, setEdit] = useState(false);
  const openingEditor = useRef(false);
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const can = connected(seat, mode, network?.prefs);
  const leave =
    state === "invited" ? "拒绝邀请" : owner ? "解散群聊" : "退出群聊";
  async function action(kind: "mute" | "join" | "leave") {
    setError("");
    setBusy(true);
    try {
      if (kind === "mute")
        await manage(key, { action: "mute", value: !muted.includes(key) });
      else {
        await groupApi.edit({ edit: { action: kind, id: room.id } });
        close();
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  if (batch) return <RoomForm batch scope={seat} close={close} />;
  if (edit) return <RoomForm seat={seat} close={close} />;
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v && !busy) close();
      }}
    >
      <DialogContent
        className="room-panel"
        finalFocus={() => !openingEditor.current}
      >
        <DialogHeader>
          <DialogTitle className="pr-5 wrap-anywhere">{room.name}</DialogTitle>
          <DialogDescription>
            {groupType(seat)} · {groupStatus(seat)} · {joined(seat).length}{" "}
            位成员 ·{" "}
            {
              joined(seat).filter((m) =>
                m.id === me ? can : !!memberPeer(m.id),
              ).length
            }{" "}
            人在线
          </DialogDescription>
        </DialogHeader>
        {room.announcement && (
          <div className="room-preview">
            <b>
              <Pin className="inline size-4" /> 群公告
            </b>
            <p>{room.announcement}</p>
          </div>
        )}
        <MemberList members={room.members}>
          {(m) => {
            const peer = memberPeer(m.id);
            return (
              <div key={m.id} className="room-row">
                <span className="mini-face">{m.nick[0]}</span>
                <div className="flex-1 min-w-0">
                  <strong className="truncate">
                    {m.nick}
                    {m.id === me ? "（我）" : ""}
                  </strong>
                  <small>
                    {m.id === room.owner
                      ? "群主"
                      : m.joined
                        ? "成员"
                        : "待加入"}{" "}
                    · {m.id.slice(-6)}
                  </small>
                </div>
                <small>{(m.id === me ? can : peer) ? "在线" : "离线"}</small>
              </div>
            );
          }}
        </MemberList>
        {owner && state === "active" && (
          <Button
            disabled={!can}
            variant="outline"
            onClick={() => {
              // The editor takes focus immediately. Keep the closing panel from moving it back to the hidden header.
              openingEditor.current = true;
              setEdit(true);
            }}
          >
            <Settings2 />
            管理群聊与邀请成员
          </Button>
        )}
        {seat.native && state === "active" && !waitingForOwner(seat) && (
          <Button
            disabled={!can || !fileMembers(peers, seat).length}
            variant="outline"
            onClick={() => {
              openingEditor.current = true;
              setBatch(true);
            }}
          >
            <FilePlus2 /> 分别发送文件
          </Button>
        )}
        {waitingForOwner(seat) && (
          <Button
            disabled={!can || !memberPeer(room.owner) || busy}
            onClick={() => action("join")}
          >
            重新同步成员
          </Button>
        )}
        {state === "invited" && (
          <Button
            disabled={
              !can || busy || (!!seat.native && !memberPeer(room.owner))
            }
            onClick={() => action("join")}
          >
            接受邀请
          </Button>
        )}
        <Button
          variant="outline"
          disabled={busy}
          onClick={() => action("mute")}
        >
          <BellOff />
          {muted.includes(key) ? "关闭免打扰" : "消息免打扰"}
        </Button>
        {["active", "invited"].includes(state) && (
          <>
            {confirm && (
              <p>
                确认{leave}？本地记录将保留。
                {owner ? "所有成员将停止收发群消息。" : ""}
              </p>
            )}
            <Button
              variant={confirm ? "destructive" : "ghost"}
              disabled={!can || busy}
              onClick={() => (confirm ? action("leave") : setConfirm(true))}
            >
              <LogOut />
              {confirm ? "确认" : ""}
              {leave}
            </Button>
          </>
        )}
        {error && (
          <p role="alert" className="file-error">
            {error}
          </p>
        )}
      </DialogContent>
    </Dialog>
  );
}

export function MemberPicker({
  seat,
  insert,
}: {
  seat: Seat;
  insert: (value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        variant="ghost"
        size="icon"
        aria-label="提及成员"
        title="@成员"
        onClick={() => setOpen(true)}
      >
        <AtSign />
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>提及成员</DialogTitle>
            <DialogDescription>
              {seat.native
                ? "将插入 @昵称，以普通文字发给内网通成员。"
                : "选中后会在输入框中插入成员昵称。"}
            </DialogDescription>
          </DialogHeader>
          <MemberList members={joined(seat).filter((m) => m.id !== seat.me)}>
            {(m) => (
              <button
                key={m.id}
                className="room-row"
                onClick={() => {
                  setOpen(false);
                  insert(mention(seat, m) + " ");
                }}
              >
                <span className="mini-face">{m.nick[0]}</span>
                {mention(seat, m)}
              </button>
            )}
          </MemberList>
        </DialogContent>
      </Dialog>
    </>
  );
}

const labels: Record<string, string> = {
  sent: "已发送",
  offline: "离线",
  queued: "准备中",
  changed: "源已变化，请重选",
  interrupted: "已中断",
  pending: "待确认",
  delivered: "已送达",
  failed: "未确认",
  cancelled: "已取消",
  rejected: "已拒收",
};
export function DeliveryInfo({
  m,
  thread,
}: {
  m: Pick<Message, "transfer" | "details"> & { id?: number };
  thread?: string;
}) {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  const progress = useSession((s) => (open ? s.progressByMember : null));
  const list = m.details!.deliveries;
  const focus = useDialogFocus();
  const share = m.transfer?.group_share;
  const peers = useSession((s) => (open && share ? s.peers : null));
  const nodes = peers && utalkNodes(peers);
  const until = share?.auto_until ?? 0;
  const [outcome, setOutcome] = useState("");
  const retryable = (status: string) =>
    status === "failed" ||
    (!!share?.durable && ["interrupted", "offline"].includes(status));
  const count = list.filter((d) => d.uid && retryable(d.status)).length;
  const [selected, select] = useState<string>();
  const [switching, setSwitching] = useState(false);
  const retry = list.find(
    (d) =>
      d.uid &&
      d.uid === selected &&
      !d.individual &&
      !nodes?.has(d.member.id) &&
      ["failed", "interrupted"].includes(d.status),
  );
  async function batch() {
    if (!m.transfer || switching) return;
    setSwitching(true);
    setOutcome("");
    setError("");
    try {
      const n = await transferApi.retryGroupBatch({
        uid: m.transfer.uid,
      });
      setOutcome(`已重新邀请 ${n} 人`);
    } catch (e) {
      setError(String(e));
    } finally {
      setSwitching(false);
    }
  }
  async function resend() {
    if (!retry || !m.transfer || switching) return;
    setSwitching(true);
    setError("");
    try {
      await transferApi.retryGroupFile({
        uid: m.transfer.uid,
        recipient: retry.uid,
        toDirect: true,
      });
      select(undefined);
    } catch (e) {
      setError(String(e));
    } finally {
      setSwitching(false);
    }
  }
  const sent = list.filter(
    (d) => d.status === "delivered" || d.status === "sent",
  ).length;
  const native =
    thread?.startsWith("room:nwt:") || list.some((d) => d.status === "sent");
  const action = m.transfer || native ? "已发送" : "已送达";
  return (
    <>
      <button
        className="delivery-button"
        onClick={() => {
          focus.release();
          select(undefined);
          setError("");
          setOutcome("");
          setOpen(true);
        }}
        title={native ? "查看成员发送情况" : "查看成员送达情况"}
      >
        <CircleCheck />
        {action} {sent}/{list.length}
      </button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent
          finalFocus={focus.opener}
          className="max-h-[92dvh] overflow-y-auto sm:max-w-xl"
        >
          <DialogHeader>
            <DialogTitle>
              {native ? "成员发送情况" : "成员送达情况"}
            </DialogTitle>
            <DialogDescription>
              {action} {sent} / {list.length} ·{" "}
              {native ? "原生群文字无送达回执，" : ""}
              {!m.transfer
                ? "只可向原消息中离线或未确认的成员补发。"
                : until * 1000 > Date.now()
                  ? "离线或断线成员上线时自动补发，有效至 " +
                    new Date(until * 1000).toLocaleString() +
                    "。"
                  : until
                    ? "自动补发已过期。"
                    : "离线成员不会自动补发。"}
              {list.some((d) => d.individual) &&
                " 单聊接收的文件中断后，可重试对应成员，请对方选择「续传」。"}
              {m.transfer?.group_share &&
                (!m.transfer.folder || share?.durable) &&
                list.some((d) => !d.individual && retryable(d.status)) &&
                " 经典版点群卡片「接收」可能从头下载。"}
            </DialogDescription>
          </DialogHeader>
          {open &&
            !m.transfer &&
            thread &&
            m.id != null &&
            list.some(
              (d) => d.status === "offline" || d.status === "failed",
            ) && <MessageRetries thread={thread} id={m.id} />}
          {!retry && share?.durable && count > 0 && (
            <Button variant="outline" disabled={switching} onClick={batch}>
              批量重试未完成成员（{count}）
            </Button>
          )}
          {outcome && (
            <p role="status" className="hint">
              {outcome}
            </p>
          )}
          {retry ? (
            <>
              <p className="text-sm wrap-anywhere">
                仅向「{retry.member.nick}」单聊补发「{m.transfer?.file.name}
                」。原群卡片的残片无法沿用，首次补发可能从头下载。之后可在这里重试，单聊邀请无法撤回。
              </p>
              <DialogFooter>
                <Button
                  variant="outline"
                  disabled={switching}
                  onClick={() => select(undefined)}
                >
                  返回
                </Button>
                <Button disabled={switching} onClick={resend}>
                  确认单聊补发
                </Button>
              </DialogFooter>
            </>
          ) : (
            <div className="room-list">
              {list.map((d) => {
                const recipientUid = d.uid;
                const current = d.uid ? progress?.[d.uid] : undefined;
                return (
                  <div key={d.member.id} className="room-row flex-wrap">
                    <span className="mini-face">{d.member.nick[0]}</span>
                    <span className="min-w-32 flex-1">
                      <span className="block truncate">
                        {d.member.nick}
                        {d.individual && " · 单聊接收"}
                      </span>
                      {current &&
                        d.status === "pending" &&
                        current.stage === "transferring" && (
                          <progress
                            className="block mt-1 h-1.5 w-full accent-primary"
                            aria-label={d.member.nick + " 的传输进度"}
                            value={current.done}
                            max={Math.max(1, current.file.size)}
                          />
                        )}
                      {current &&
                        d.status === "pending" &&
                        current.stage === "transferring" &&
                        !current.paused && (
                          <small className="block text-muted-foreground">
                            {estimate(
                              current.file.size - current.done,
                              current.bps ?? 0,
                            )}
                          </small>
                        )}
                      {d.summary?.reason && (
                        <small className="block text-destructive">
                          {d.summary.reason}
                        </small>
                      )}
                      {d.status === "failed" &&
                        share?.durable &&
                        !d.summary?.reason && (
                          <small className="block text-muted-foreground">
                            上次发送结果未知，请先核对
                          </small>
                        )}
                      {!!d.summary?.elapsed_ms && !m.transfer?.file.image && (
                        <small className="block text-muted-foreground">
                          {metrics(d.summary)}
                          {d.summary.resumed > 0
                            ? " · 沿用 " +
                              (d.status === "delivered"
                                ? reused(d.summary.resumed, d.summary.done)
                                : formatSize(d.summary.resumed))
                            : d.status === "delivered" &&
                              (d.summary.repeated
                                ? " · 从头重传，沿用 0 B"
                                : " · 完整传输")}
                        </small>
                      )}
                    </span>
                    <span>
                      {current &&
                      d.status === "pending" &&
                      current.stage === "transferring"
                        ? current.paused
                          ? "已暂停"
                          : Math.min(
                              99,
                              Math.floor(
                                (current.done * 100) /
                                  Math.max(1, current.file.size),
                              ),
                            ) + "%"
                        : d.uid && d.status === "pending"
                          ? current?.stage === "queued"
                            ? "排队中"
                            : "等待接收"
                          : d.uid && d.status === "failed"
                            ? "待重试"
                            : d.uid && d.status === "delivered"
                              ? "已发送"
                              : (labels[d.status] ?? d.status)}
                    </span>
                    <div className="ml-auto flex flex-wrap items-center gap-1 empty:hidden">
                      {current && d.status === "pending" && (
                        <TaskControls item={current} />
                      )}
                      {recipientUid &&
                        m.transfer?.group_share &&
                        (!m.transfer.folder || share?.durable) &&
                        ["failed", "interrupted"].includes(d.status) &&
                        !d.individual &&
                        !nodes?.has(d.member.id) &&
                        (share?.durable || !!d.summary?.done) && (
                          <Button
                            size="sm"
                            variant="outline"
                            onClick={() => {
                              setError("");
                              select(d.uid);
                            }}
                          >
                            单聊补发
                          </Button>
                        )}
                      {recipientUid &&
                        m.transfer?.group_share &&
                        (retryable(d.status) || d.status === "delivered") && (
                          <Button
                            size="sm"
                            variant="outline"
                            disabled={switching}
                            onClick={() => {
                              setSwitching(true);
                              setError("");
                              setOutcome("");
                              transferApi
                                .retryGroupFile({
                                  uid: m.transfer!.uid,
                                  recipient: recipientUid,
                                })
                                .catch((e) => setError(String(e)))
                                .finally(() => setSwitching(false));
                            }}
                          >
                            {d.status === "delivered" ? "再发一次" : "重试"}
                          </Button>
                        )}
                      {recipientUid &&
                        share?.durable &&
                        retryable(d.status) && (
                          <Button
                            size="sm"
                            variant="outline"
                            disabled={switching}
                            onClick={() => {
                              setError("");
                              transferApi
                                .cancelGroupJob({
                                  uid: m.transfer!.uid,
                                  recipient: recipientUid,
                                })
                                .catch((e) => setError(String(e)));
                            }}
                          >
                            取消补发
                          </Button>
                        )}
                      {recipientUid &&
                        d.status === "pending" &&
                        current?.stage === "transferring" && (
                          <Button
                            size="sm"
                            variant="outline"
                            onClick={() =>
                              transferApi
                                .pause({
                                  uid: recipientUid,
                                  paused: !current.paused,
                                })
                                .catch((e) => setError(String(e)))
                            }
                          >
                            {current.paused ? "继续" : "暂停"}
                          </Button>
                        )}
                      {recipientUid && d.status === "pending" && (
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={() =>
                            transferApi
                              .cancel({ uid: recipientUid })
                              .catch((e) => setError(String(e)))
                          }
                        >
                          取消
                        </Button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
          {error && <p className="file-error">{error}</p>}
        </DialogContent>
      </Dialog>
    </>
  );
}
