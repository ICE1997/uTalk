import { messageApi } from "@/api/messages";
import { useEffect, useState } from "react";
import { CalendarDays, ChevronLeft, ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { useSession } from "@/stores/session";

type Day = {
  first: number | null;
  count: number;
  previous: number | null;
  next: number | null;
};
function localDate(ms: number) {
  const d = new Date(ms);
  return [
    d.getFullYear(),
    String(d.getMonth() + 1).padStart(2, "0"),
    String(d.getDate()).padStart(2, "0"),
  ].join("-");
}

export function HistoryDate({ thread, at }: { thread: string; at?: number }) {
  const [value, setValue] = useState<string | null>(null);
  const [day, show] = useState<Day>();
  const [error, fail] = useState("");
  function choose(date: string | null) {
    show(undefined);
    fail("");
    setValue(date);
  }
  useEffect(() => {
    if (!value) return;
    const start = new Date(value + "T00:00:00");
    const end = new Date(
      start.getFullYear(),
      start.getMonth(),
      start.getDate() + 1,
    );
    if (!Number.isFinite(end.getTime())) return;
    let active = true;
    messageApi
      .day({
        key: thread,
        start: start.getTime(),
        end: end.getTime(),
      })
      .then((result) => {
        if (active) show(result);
      })
      .catch((e) => {
        if (active) fail(String(e));
      });
    return () => {
      active = false;
    };
  }, [thread, value]);
  return (
    <>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="按日期跳转"
        title="按日期跳转"
        onClick={() => choose(localDate(at ?? Date.now()))}
      >
        <CalendarDays />
      </Button>
      <Dialog
        open={value !== null}
        onOpenChange={(open) => {
          if (!open) choose(null);
        }}
      >
        <DialogContent className="sm:max-w-sm">
          <DialogHeader>
            <DialogTitle>按日期跳转</DialogTitle>
            <DialogDescription>
              按本机日期定位消息，箭头会跳过没有记录的日子。
            </DialogDescription>
          </DialogHeader>
          <div className="flex items-center gap-2">
            <Button
              variant="outline"
              size="icon"
              aria-label="上个有记录的日期"
              disabled={day?.previous == null}
              onClick={() => {
                if (day?.previous != null) choose(localDate(day.previous));
              }}
            >
              <ChevronLeft />
            </Button>
            <Input
              aria-label="聊天日期"
              type="date"
              min="1970-01-01"
              max="9999-12-31"
              className="min-w-0"
              value={value ?? ""}
              onChange={(e) => choose(e.target.value)}
            />
            <Button
              variant="outline"
              size="icon"
              aria-label="下个有记录的日期"
              disabled={day?.next == null}
              onClick={() => {
                if (day?.next != null) choose(localDate(day.next));
              }}
            >
              <ChevronRight />
            </Button>
          </div>
          <div className="flex items-center justify-between gap-2">
            <small aria-live="polite" className="text-muted-foreground">
              {error ||
                (!value
                  ? "请选择日期"
                  : !day
                    ? "正在查找…"
                    : day.count
                      ? "当天 " + day.count + " 条记录"
                      : "当天没有记录")}
            </small>
            <Button
              disabled={!day?.first}
              onClick={() => {
                if (!day?.first) return;
                choose(null);
                void useSession.getState().locate(thread, day.first);
              }}
            >
              跳到当天首条
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
