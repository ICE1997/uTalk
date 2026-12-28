import { invoke } from "@tauri-apps/api/core";
import { listen, type EventCallback } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { CommandError, reportLocked } from "./errors";

// 命令失败时统一抛出 CommandError：message 保留后端提示，code 供界面区分原因。
async function request<T>(
  name: string,
  args?: Record<string, unknown>,
): Promise<T> {
  try {
    return await invoke<T>(name, args);
  } catch (error) {
    const failure = CommandError.from(error);
    if (failure.code === "locked") reportLocked();
    throw failure;
  }
}

export function command<Args extends Record<string, unknown>, Result = void>(
  name: string,
) {
  return (args: Args) => request<Result>(name, args);
}

export function query<Result = void>(name: string) {
  return () => request<Result>(name);
}

export function subscription<Payload = void>(name: string) {
  return (handle: EventCallback<Payload>) => listen<Payload>(name, handle);
}

/** The current window's caption actions, for the Windows title bar. */
export const currentWindow = {
  minimize: () => getCurrentWindow().minimize(),
  toggleMaximize: () => getCurrentWindow().toggleMaximize(),
  close: () => getCurrentWindow().close(),
  isMaximized: () => getCurrentWindow().isMaximized(),
  onResized: (handle: () => void) => getCurrentWindow().onResized(handle),
};
