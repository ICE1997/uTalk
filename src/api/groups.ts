import { command, query } from "./transport";
import type { Peer } from "@/types/session";
import type { Seat } from "@/types/rooms";
import type { RoomTextTask } from "@/types/generated";
import type { RoomTarget, Origin } from "./messages";
type Edit =
  | ({
      action: "save";
      name: string;
      announcement: string;
      members: string[];
    } & RoomTarget)
  | { action: "join" | "leave"; id: string };
type RoomMessage = { key: string; id: number };
type Recipients = RoomMessage & { members: string[] };
/** A member's group text awaiting a retry. The desktop sends `status` as text. */
export type RoomTask = Omit<RoomTextTask, "status"> & {
  status: "offline" | "failed";
};
export const groupApi = {
  rooms: query<Seat[]>("room_list"),
  edit: command<{ edit: Edit }>("edit_room"),
  post: command<{
    room: RoomTarget;
    text: string;
    reply?: number | null;
    mentions: string[];
    automatic?: boolean;
    source?: Origin;
  }>("post_room"),
  batch: command<
    {
      peers: Peer[];
      text: string;
      tokens: string[];
      options: {
        routes: ({ key: string; wait: boolean } | null)[];
        pictures: string[];
      };
    },
    { submitted: string[]; failures: string[]; queued: number }[]
  >("send_batch"),
  tasks: command<RoomMessage, RoomTask[]>("room_text_tasks"),
  retryText: command<Recipients, number>("retry_room_text"),
  cancelText: command<Recipients, number>("cancel_room_text"),
};
