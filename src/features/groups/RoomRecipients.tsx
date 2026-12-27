import { Select } from "@/components/ui/select";
import { contactGroup as group } from "@/features/contacts/contactDirectory";
import { useMemo, useState } from "react";
import { Check, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { displayName, displayEndpoint } from "@/stores/session";
import type { useRoomRecipients } from "./roomContacts";

type Props = {
  selection: ReturnType<typeof useRoomRecipients>;
  review: boolean;
  setError: (error: string) => void;
};
export function RoomRecipients({ selection, review, setError }: Props) {
  const {
    recipients,
    keyOf,
    ids,
    setIds,
    max,
    toggle,
    mode,
    batch,
    native,
    chosen,
    removed,
  } = selection;
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("");

  const term = query.trim().toLowerCase();
  const groupList = useMemo(
    () => Array.from(new Set(recipients.map(group))),
    [recipients],
  );
  const options = useMemo(
    () =>
      recipients.filter(
        (p) =>
          (!category || group(p) === category) &&
          [displayName(p), p.nick, p.addr].some((v) =>
            v.toLowerCase().includes(term),
          ),
      ),
    [recipients, category, term],
  );

  return (
    <>
      {!review && (
        <>
          <div className="room-filter">
            <Input
              aria-label="搜索可选联系人"
              type="search"
              placeholder="搜索联系人、IP"
              value={query}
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
                  new Set([...ids, ...options.map(keyOf)]),
                );
                if (list.length > max) setError("最多选择 " + max + " 人");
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
            {options.map((p) => {
              const id = keyOf(p);
              const selected = ids.includes(id);
              return (
                <button
                  key={p.key}
                  className="room-row"
                  aria-pressed={selected}
                  disabled={ids.length >= max && !selected}
                  onClick={() => toggle(id)}
                >
                  <span className="mini-face">{displayName(p)[0]}</span>
                  <div className="flex-1 min-w-0">
                    <strong className="truncate">{displayName(p)}</strong>
                    <small>
                      {group(p)} · {displayEndpoint(p)}
                    </small>
                  </div>
                  <small>{p.node ? "uTalk" : p.client}</small>
                  <span className="pick-dot">{selected && <Check />}</span>
                </button>
              );
            })}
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
            {review && p ? " · " + p.addr.split(":")[0] : !review && <X />}
          </button>
        ))}
      </div>
      {!!removed.length && (
        <p className="file-error">
          将移除 {removed.map((m) => m.nick).join("、")}
        </p>
      )}
    </>
  );
}
