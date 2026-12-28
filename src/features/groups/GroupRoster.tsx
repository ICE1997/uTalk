import { useState } from "react";
import { Search } from "lucide-react";
import { Input } from "@/components/ui/input";
import { avatarTone } from "@/stores/appearance";
import type { Seat } from "@/types/rooms";
import { joined, waitingForOwner } from "@/lib/rooms";

export function GroupRoster({
  seat,
  close,
  manage,
}: {
  seat: Seat;
  close: () => void;
  manage: () => void;
}) {
  const [filter, setFilter] = useState("");
  const members = joined(seat);
  const word = filter.trim().toLowerCase();
  const matches = members.filter(
    (m) =>
      m.nick.toLowerCase().includes(word) || m.id.toLowerCase().includes(word),
  );
  return (
    <section
      className="group-roster"
      aria-label="群成员列表"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          close();
        }
      }}
    >
      <div className="roster-heading">
        <strong>成员</strong>
        <small>{members.length}</small>
        <button type="button" className="roster-manage" onClick={manage}>
          管理
        </button>
      </div>
      {waitingForOwner(seat) && <small>等待群主同步，以下为上次名单</small>}
      <label className="searchbox">
        <Search />
        <Input
          type="search"
          placeholder="查找群成员"
          aria-label="筛选侧栏群成员"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
      </label>
      <ul>
        {matches.map((m) => (
          <li key={m.id} title={m.nick + " · " + m.id}>
            <span data-tone={avatarTone(m.nick)}>{Array.from(m.nick)[0]}</span>
            <span className="truncate">{m.nick}</span>
            {m.id === seat.me && <small>我</small>}
            {m.id === seat.room.owner && (
              <small className="roster-role">群主</small>
            )}
          </li>
        ))}
        {!matches.length && <li>没有匹配的群成员</li>}
      </ul>
    </section>
  );
}
