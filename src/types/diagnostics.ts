export type Native = {
  nativeOnly?: boolean;
  enabled: boolean;
  secureOnly: boolean;
  hasTargets: boolean;
  discovery: boolean;
  sessions: boolean;
  files: boolean;
  retrySeconds: number | null;
  devices: number;
  profiles: number;
  chat: number;
  filePeers: number;
  folderPeers: number;
  groupPeers: number;
  tracing: boolean;
  commands: {
    code: number;
    outgoing: boolean;
    known: boolean;
    count: number;
  }[];
  events: {
    signal:
      | "discoveryUnavailable"
      | "sessionUnavailable"
      | "listenerRestored"
      | "announcementFailed"
      | "sessionLost"
      | "handshakeTimeout"
      | "invalidFrame"
      | "retry"
      | "reconnected"
      | "identityConflict"
      | "nativeOnly"
      | "rosterRetry"
      | "presenceProbe"
      | "shareStartRequested"
      | "shareResumeRequested"
      | "shareResumed"
      | "shareRestarted"
      | "profileUpdated"
      | "duplicateMessage"
      | "messageDeferred"
      | "receiptTimeout"
      | "fileCompleted"
      | "fileFailed"
      | "fileTimeout"
      | "fileConnectionLost"
      | "fileAccessDenied"
      | "fileInvalid"
      | "fileCancelled"
      | "fileRejected"
      | "reverseRequested"
      | "reverseConnected"
      | "reverseFailed"
      | "reverseDialed"
      | "reverseDirect";
    agoSeconds: number;
    count: number;
  }[];
};
export type Report = {
  state: "disconnected" | "local" | "waiting" | "lan";
  native: Native | null;
  recovery: {
    wakes: number;
    adapterChanges: number;
    interruptions: number;
    restored: number;
  };
};
