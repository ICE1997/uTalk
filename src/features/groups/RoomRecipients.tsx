import { Select } from "@/components/ui/select";
import { contactGroup as group } from "@/features/contacts/contactDirectory";
import { useContactSearch } from "@/features/contacts/contactSearch";
import { useMemo, useState } from "react";
import { Check, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { displayName, displayEndpoint } from "@/stores/session";
import type { useRoomRecipients } from "./roomContacts";
import { destination } from "@/lib/recipientDelivery";

type Props = {
  selection: ReturnType<typeof useRoomRecipients>;
  review: boolean;
  setError: (error: string) => void;
  files?: boolean;
};
export function RoomRecipients({
  selection,
  review,
  setError,
  files = false,
}: Props) {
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

  const match = useContactSearch(query);
  const groupList = useMemo(
    () => Array.from(new Set(recipients.map(group))),
    [recipients],
  );
  const options = useMemo(
    () =>
      match(
        category ? recipients.filter((p) => group(p) === category) : recipients,
      ),
    [recipients, category, match],
  );

  const chips = (!selection.creating || chosen.length > 0) && (
    <div className="chosen-room">
      {!selection.creating && (
        <b>
          {batch ? "收件人" : "成员"} {ids.length} / {max}
        </b>
      )}
      {chosen.map(({ id, p, m }) => (
        <button
          type="button"
          key={id}
          disabled={review}
          onClick={() => toggle(id)}
        >
          {p ? displayName(p) : m?.nick || "已离线"}
          {review && p ? " · " + p.addr.split(":")[0] : !review && <X />}
          {batch && p && destination(p, files)?.wait && " · 待发"}
        </button>
      ))}
    </div>
  );
  return (
    <>
      {chips}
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
                  <small>
                    {batch && destination(p, files)?.wait
                      ? p.online
                        ? "待发"
                        : "离线"
                      : p.node
                        ? "uTalk"
                        : p.client}
                  </small>
                  <span className="pick-dot">{selected && <Check />}</span>
                </button>
              );
            })}
            {!options.length && (
              <p className="room-empty">
                {!mode && !batch
                  ? "请先开始发现或连接本机测试"
                  : batch
                    ? "暂无匹配的收件人"
                    : native
                      ? "暂无支持原生群聊的在线设备"
                      : "暂无匹配的在线群聊联系人"}
              </p>
            )}
          </div>
        </>
      )}
      {!!removed.length && (
        <p className="file-error">
          将移除 {removed.map((m) => m.nick).join("、")}
        </p>
      )}
    </>
  );
}
