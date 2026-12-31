const sameYear = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});
const otherYear = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "numeric",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});

/** A date and time to the minute: 1月1日 19:22, with the year when it differs. */
export function when(ms: number) {
  const date = new Date(ms);
  return (
    date.getFullYear() === new Date().getFullYear() ? sameYear : otherYear
  ).format(date);
}
