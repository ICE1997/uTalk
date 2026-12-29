import { groupApi } from "@/api/groups";
import { useState, useRef } from "react";
import { FilePlus2, BellOff, LogOut, Settings2, Pin } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Switch } from "@base-ui/react/switch";
import { useSession } from "@/stores/session";
import { reliableFiles, setReliableFiles } from "@/lib/groupFiles";
import type { Seat } from "@/types/rooms";
import {
  connected,
  joined,
  groupStatus,
  groupType,
  waitingForOwner,
} from "@/lib/rooms";
import { RoomForm } from "./RoomForm";
import { MemberList } from "./RoomMembers";
import { useRoomPresence } from "./roomContacts";

export function RoomPanel({ seat, close }: { seat: Seat; close: () => void }) {
  const { room, me, state } = seat;

  const owner = me === room.owner;
  const key = "room:" + room.id;
  const { manage } = useSession.getState();
  const muted = useSession((s) => s.muted.includes(key));
  const can = useSession((s) => connected(seat, s.mode, s.network?.prefs));
  const { online, canSendFiles } = useRoomPresence(seat);
  const isOnline = (id: string) => (id === me ? can : online.includes(id));
  const members = joined(seat);
  const [view, setView] = useState<"panel" | "batch" | "edit">("panel");
  const openingEditor = useRef(false);
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [reliable, setReliable] = useState(() => reliableFiles(key));
  function openForm(next: "batch" | "edit") {
    // 表单接管焦点，关闭侧面板时不要把焦点移回已隐藏的标题栏。
    openingEditor.current = true;
    setView(next);
  }
  const leave =
    state === "invited" ? "拒绝邀请" : owner ? "解散群聊" : "退出群聊";
  async function action(kind: "mute" | "join" | "leave") {
    setError("");
    setBusy(true);
    try {
      if (kind === "mute") await manage(key, { action: "mute", value: !muted });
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
  if (view === "batch") return <RoomForm batch scope={seat} close={close} />;
  if (view === "edit") return <RoomForm seat={seat} close={close} />;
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
            {groupType(seat)} · {groupStatus(seat)} · {members.length} 位成员 ·{" "}
            {members.filter((m) => isOnline(m.id)).length} 人在线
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
          {(m) => (
            <div key={m.id} className="room-row">
              <span className="mini-face">{m.nick[0]}</span>
              <div className="flex-1 min-w-0">
                <strong className="truncate">
                  {m.nick}
                  {m.id === me ? "（我）" : ""}
                </strong>
                <small>
                  {m.id === room.owner ? "群主" : m.joined ? "成员" : "待加入"}{" "}
                  · {m.id.slice(-6)}
                </small>
              </div>
              <small>{isOnline(m.id) ? "在线" : "离线"}</small>
            </div>
          )}
        </MemberList>
        {owner && state === "active" && (
          <Button
            disabled={!can}
            variant="outline"
            onClick={() => openForm("edit")}
          >
            <Settings2 />
            管理群聊与邀请成员
          </Button>
        )}
        {seat.native && state === "active" && !waitingForOwner(seat) && (
          <Button
            disabled={!can || !canSendFiles}
            variant="outline"
            onClick={() => openForm("batch")}
          >
            <FilePlus2 /> 分别发送文件
          </Button>
        )}
        {waitingForOwner(seat) && (
          <Button
            disabled={!can || !online.includes(room.owner) || busy}
            onClick={() => action("join")}
          >
            重新同步成员
          </Button>
        )}
        {state === "invited" && (
          <Button
            disabled={
              !can || busy || (!!seat.native && !online.includes(room.owner))
            }
            onClick={() => action("join")}
          >
            接受邀请
          </Button>
        )}
        {seat.native && state === "active" && (
          <div className="preference">
            <div>
              <label htmlFor="reliable-files">文件逐人发送</label>
              <p>
                {reliable
                  ? "支持续传，离线成员 24 小时内补发"
                  : "离线成员不补发"}
              </p>
            </div>
            <Switch.Root
              className="setting-switch"
              id="reliable-files"
              aria-label="文件逐人发送"
              checked={reliable}
              onCheckedChange={(v) => {
                setReliableFiles(key, v);
                setReliable(v);
              }}
            >
              <Switch.Thumb />
            </Switch.Root>
          </div>
        )}
        <Button
          variant="outline"
          disabled={busy}
          onClick={() => action("mute")}
        >
          <BellOff />
          {muted ? "关闭免打扰" : "消息免打扰"}
        </Button>
        {["active", "invited"].includes(state) && (
          <>
            {confirm && (
              <p>
                确认{leave}？{owner ? "所有成员将停止收发群消息。" : ""}
                本地记录保留。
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
