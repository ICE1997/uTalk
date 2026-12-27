export type Member = { id: string; nick: string; joined: boolean };

export type Room = {
  id: string;
  version: number;
  owner: string;
  name: string;
  members: Member[];
  announcement: string;
};

export type Seat = {
  native?: { synced: boolean; confirmed: boolean };
  me: string;
  room: Room;
  state: "active" | "invited" | "left" | "removed" | "closed";
};

export type Delivery = {
  individual?: boolean;
  summary?: {
    reason?: string;
    done: number;
    resumed: number;
    elapsed_ms: number;
    repeated: boolean;
  };
  member: Member;
  uid?: string;
  status: string;
};

export type PostDetails = {
  document?: string;
  id: string;
  author: Member;
  mentions: string[];
  reply?: { author: string; name: string; id: string; excerpt: string };
  deliveries: Delivery[];
};
