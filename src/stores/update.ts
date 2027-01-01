import { create } from "zustand";
import { updateApi } from "@/api/update";

type UpdateState = {
  /** Set by a successful check. */
  current: string;
  /** A newer release from the last check. */
  version: string | null;
  /** A portable copy: install opens the download page instead. */
  manual: boolean;
  checking: boolean;
  /** Download progress while installing. */
  percent: number | null;
  error: string;
  dismissed: boolean;
  check: (quiet?: boolean) => Promise<void>;
  install: () => Promise<void>;
};

export const useUpdate = create<UpdateState>((set, get) => ({
  current: "",
  version: null,
  manual: false,
  checking: false,
  percent: null,
  error: "",
  dismissed: false,
  async check(quiet = false) {
    if (get().checking) return;
    set({ checking: true, error: "" });
    try {
      const { current, version, manual } = await updateApi.check();
      set({ current, version, manual, dismissed: false });
    } catch (e) {
      // Offline or no release reachable: an automatic check stays silent.
      if (!quiet) set({ error: String(e) });
    } finally {
      set({ checking: false });
    }
  },
  async install() {
    if (get().percent !== null) return;
    if (get().manual) {
      set({ error: "" });
      await updateApi.install().catch((e) => set({ error: String(e) }));
      return;
    }
    set({ percent: 0, error: "" });
    const stop = await updateApi.progress((e) =>
      set({ percent: e.payload.percent }),
    );
    try {
      await updateApi.install();
    } catch (e) {
      set({ error: String(e), percent: null });
    } finally {
      stop();
    }
  },
}));
