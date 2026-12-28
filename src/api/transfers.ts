import { command, query } from "./transport";
import type { Transfer, TransferRecord, Peer } from "@/types/session";
import type { PickedFile, Filter, Limits } from "@/types/transfers";
import type { RoomTarget } from "./messages";
type FileRef = { uid: string };
type ImagePolicy = { key: string; scope: string; mib?: number };
export type CompositionPart =
  | { kind: "text"; text: string; mentions: string[] }
  | { kind: "image"; data: string }
  | { kind: "file"; token: string; picture: boolean }
  | { kind: "memberFile"; token: string; automatic: boolean };
export type Composition = {
  key: string;
  peer: Peer;
  room?: RoomTarget;
  reply?: number;
  parts: CompositionPart[];
};
export const transferApi = {
  recent: query<TransferRecord[]>("recent_transfers"),
  page: command<{ filter: Filter & { before?: number } }, TransferRecord[]>(
    "file_page",
  ),
  limits: query<Limits>("transfer_limits"),
  setLimits: command<{ limits: Limits }, Limits>("transfer_limits"),
  tune: command<FileRef & { first: boolean; rate: number | null }>(
    "tune_transfer",
  ),
  preview: command<FileRef, string>("preview"),
  adjacent: command<FileRef, (Transfer | null)[]>("adjacent_images"),
  saveCopy: command<FileRef, string | null>("save_copy"),
  reveal: command<FileRef>("reveal"),
  retry: command<FileRef & { key: string }>("retry_file"),
  receiveAgain: command<FileRef>("receive_again"),
  cancel: command<FileRef>("cancel_file"),
  push: command<FileRef>("push_file"),
  pause: command<FileRef & { paused: boolean }>("pause_file"),
  accept: command<FileRef & { collision: string; saveAs?: boolean }>(
    "accept_file",
  ),
  // 不传 recipients 时重试该卡片下的全部失败任务。选定成员时必须传原任务 UID 列表。
  retryGroupBatch: command<
    FileRef & { recipients?: string[]; interruptedOnly?: boolean },
    number
  >("retry_group_batch"),
  retryGroupFile: command<FileRef & { recipient?: string; toDirect?: boolean }>(
    "retry_group_file",
  ),
  cancelGroupJob: command<FileRef & { recipient: string }>("cancel_group_job"),
  choose: query<PickedFile[]>("choose_files"),
  chooseFiles: command<{ dropToken?: string; folder: boolean }, PickedFile[]>(
    "choose_files",
  ),
  previewSelection: command<{ token: string }, string>("preview_selection"),
  pasteFiles: query<string | null>("paste_files"),
  clip: query("screen_clip"),
  sendComposition: command<
    { draft: Composition },
    { submitted: number; error: string | null }
  >("send_composition"),
  imagePolicy: command<ImagePolicy, number>("image_policy"),
};
