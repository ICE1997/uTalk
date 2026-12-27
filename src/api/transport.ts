import { invoke } from "@tauri-apps/api/core";
import { listen, type EventCallback } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

// Tauri 拒绝请求时可能返回字符串。统一保留后端提示，调用者决定在哪个界面显示。
async function request<T>(
  name: string,
  args?: Record<string, unknown>,
): Promise<T> {
  try {
    return await invoke<T>(name, args);
  } catch (error) {
    throw String(error);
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
