import type { Peer } from "./session";

export type SecurityInfo = {
  fingerprint: string;
  policy: { trusted: Peer[]; blocked: Peer[] };
  previews: boolean;
  minutes: number;
  days: number;
};
