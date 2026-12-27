import type { Page } from "@/types/session";
export const emptyPage: Page = { messages: [], more: false };
export type PageRequests = ReturnType<typeof pageRequests>;

/** 搜索、定位、两侧翻页共用一个窗口。换会话或断开连接后，迟到的成功和失败都必须丢弃。 */
export function pageRequests() {
  let current = 0;
  return {
    begin() {
      const request = ++current;
      return () => request === current;
    },
    invalidate() {
      current++;
    },
  };
}
