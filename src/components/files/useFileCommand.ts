import { useState } from "react";
import { transferApi } from "@/api/transfers";
import type { Transfer } from "@/types/session";

export type FileCommand =
  | "accept_file"
  | "pause_file"
  | "cancel_file"
  | "push_file"
  | "reveal"
  | "save_copy"
  | "retry_group_file"
  | "receive_again";

/** Run one file action at a time, reporting its error or saved copy. */
export function useFileCommand(item: Transfer) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState("");
  async function run(
    cmd: FileCommand,
    { saveAs = false, collision = "rename" } = {},
  ) {
    if (busy) return;
    setBusy(true);
    setError("");
    setSaved("");
    try {
      const uid = item.uid;
      switch (cmd) {
        case "accept_file":
          await transferApi.accept({
            uid,
            collision,
            ...(saveAs ? { saveAs } : {}),
          });
          break;
        case "pause_file":
          await transferApi.pause({ uid, paused: !item.paused });
          break;
        case "cancel_file":
          await transferApi.cancel({ uid });
          break;
        case "push_file":
          await transferApi.push({ uid });
          break;
        case "retry_group_file":
          await transferApi.retryGroupFile({ uid });
          break;
        case "receive_again":
          await transferApi.receiveAgain({ uid });
          break;
        case "reveal":
          await transferApi.reveal({ uid });
          break;
        case "save_copy": {
          const savedPath = await transferApi.saveCopy({ uid });
          if (savedPath) setSaved(savedPath);
          break;
        }
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return { busy, error, saved, run };
}
