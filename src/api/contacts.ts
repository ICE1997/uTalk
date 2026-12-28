import { command, query } from "./transport";
import type { Profile, DirectoryEntry, Peer } from "@/types/session";
import type { Relocated } from "@/types/generated";
export type Card = { avatar: string | null; signature: string; status: number };
export const contactApi = {
  profiles: query<Profile[]>("contact_profiles"),
  directory: query<DirectoryEntry[]>("nwt_contacts"),
  saveProfile: command<
    { profile: Omit<Profile, "peer"> & { peer: Peer } },
    Profile | null
  >("save_profile"),
  avatar: command<{ addr: string; device: string }, string>("native_avatar"),
  clearDirectory: query<number>("clear_nwt"),
  merge: command<
    {
      request: {
        old: string;
        current: string;
        uid?: string | null;
        last: number | null;
        preferOld: boolean;
      };
    },
    Relocated
  >("merge_native"),
  ownCard: query<Card>("own_card"),
  saveCard: command<
    { card: Omit<Card, "avatar"> & { avatar?: string | null } },
    Card
  >("own_card"),
};
