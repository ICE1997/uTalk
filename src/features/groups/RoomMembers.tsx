import { useState, type ReactNode } from "react";
import { AtSign } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { Seat, Member } from "@/types/rooms";
import { joined, mention } from "@/lib/rooms";

export function MemberList({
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
