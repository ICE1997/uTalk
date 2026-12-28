import type { ErrorCode } from "@/types/errors";
export type { ErrorCode } from "@/types/errors";

const codes: readonly ErrorCode[] = [
  "locked",
  "notFound",
  "offline",
  "invalid",
  "conflict",
  "busy",
  "io",
  "internal",
];

/**
 * A rejected desktop command. `message` is the text to show; `String(error)`
 * returns it unchanged, so callers that only display errors need nothing else.
 */
export class CommandError extends Error {
  readonly code: ErrorCode;
  constructor(code: ErrorCode, message: string) {
    super(message);
    this.name = "CommandError";
    this.code = code;
  }
  override toString() {
    return this.message;
  }
  /** Tauri rejects with the serialized Rust error, or a string for its own failures. */
  static from(reason: unknown): CommandError {
    if (reason instanceof CommandError) return reason;
    if (reason && typeof reason === "object") {
      const { code, message } = reason as { code?: unknown; message?: unknown };
      if (typeof message === "string")
        return new CommandError(
          codes.includes(code as ErrorCode) ? (code as ErrorCode) : "internal",
          message,
        );
    }
    return new CommandError("internal", String(reason));
  }
}

const lockedListeners = new Set<() => void>();

/** Runs `handle` whenever a command is refused because the app is locked. */
export function onLocked(handle: () => void) {
  lockedListeners.add(handle);
  return () => void lockedListeners.delete(handle);
}

export function reportLocked() {
  for (const handle of lockedListeners) handle();
}

/** The command's error code, or undefined for errors that did not come from a command. */
export function errorCode(error: unknown): ErrorCode | undefined {
  return error instanceof CommandError ? error.code : undefined;
}
