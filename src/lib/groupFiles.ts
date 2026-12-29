// 内网通群的文件发送方式，按群保存在本机。"direct" 为逐人可靠发送。
const key = (thread: string) => "utalk.groupFileMode." + thread;

export function reliableFiles(thread: string) {
  try {
    return localStorage.getItem(key(thread)) === "direct";
  } catch {
    return false;
  }
}

export function setReliableFiles(thread: string, on: boolean) {
  try {
    if (on) localStorage.setItem(key(thread), "direct");
    else localStorage.removeItem(key(thread));
  } catch {
    /* A preference failure only keeps the old mode. */
  }
}
