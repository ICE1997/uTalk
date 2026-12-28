import type { Transfer } from "@/types/session";

export function formatSize(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return Number(n.toFixed(i ? 1 : 0)) + " " + units[i];
}

export function reused(bytes: number, total: number) {
  const part = (100 * bytes) / total;
  if (!total || bytes > total) return formatSize(bytes);
  const percent = part > 0 && part < 1 ? "<1" : Math.floor(part);
  return formatSize(bytes) + "（" + percent + "%）";
}

export function metrics(
  item: Pick<Transfer, "done" | "resumed" | "elapsed_ms">,
) {
  const ms = item.elapsed_ms ?? 0;
  if (!ms) return "";
  const elapsed =
    ms < 1000
      ? "<1 秒"
      : ms < 60000
        ? Math.floor(ms / 1000) + " 秒"
        : Math.floor(ms / 60000) +
          " 分 " +
          Math.floor((ms / 1000) % 60) +
          " 秒";
  const average = ((item.done - (item.resumed ?? 0)) * 1000) / ms;
  return (
    "耗时 " +
    elapsed +
    (average > 0 ? " · 平均 " + formatSize(average) + "/s" : "")
  );
}

export function estimate(left: number, bps: number) {
  if (!bps) return "正在计算速度…";
  const seconds = Math.max(1, Math.ceil(left / bps));
  const duration =
    seconds < 60
      ? seconds + " 秒"
      : seconds < 3600
        ? Math.ceil(seconds / 60) + " 分钟"
        : (seconds / 3600).toFixed(1) + " 小时";
  return formatSize(bps) + "/s · 约剩 " + duration;
}
