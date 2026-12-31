import { create } from "zustand";
import { networkApi } from "@/api/network";
import type { ScanFound } from "@/types/generated/ScanFound";

/** 扫描其他网段, kept outside the page so leaving it keeps the scan in view
 * and stoppable. One scan at a time, like the backend. */
type ScanState = {
  progress: [number, number] | null;
  found: ScanFound[] | null;
  /** Resolves with an error message, or "" on success. */
  scan: (range: string) => Promise<string>;
};

export const useScan = create<ScanState>((set, get) => ({
  progress: null,
  found: null,
  async scan(range) {
    if (get().progress) return "";
    set({ found: null, progress: [0, 0] });
    const stop = await networkApi.scanProgress((e) =>
      set({ progress: [e.payload.done, e.payload.total] }),
    );
    try {
      set({ found: await networkApi.scan({ range }) });
      return "";
    } catch (e) {
      return String(e);
    } finally {
      stop();
      set({ progress: null });
    }
  },
}));
