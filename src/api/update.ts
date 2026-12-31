import { query, subscription } from "./transport";
import type { UpdateCheck } from "@/types/generated/UpdateCheck";

export const updateApi = {
  check: query<UpdateCheck>("check_update"),
  /** Installs what the last check found; the app restarts or exits. */
  install: query("install_update"),
  progress: subscription<{ percent: number }>("utalk-update-progress"),
};
