/** Mirrors src-tauri/src/error.rs. */
export type ErrorCode =
  | "locked"
  | "notFound"
  | "offline"
  | "invalid"
  | "conflict"
  | "busy"
  | "io"
  | "internal";
export type CommandErrorData = { code: ErrorCode; message: string };
