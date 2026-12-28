import { useState } from "react";
import { Vibrate } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useSession } from "@/stores/session";
import type { Contact } from "@/types/session";

/** 振屏 for a connected 内网通 contact; the tip shows below the editor. */
export function ShakeButton({
  contact,
  fail,
}: {
  contact: Contact;
  fail: (error: string) => void;
}) {
  const [pending, setPending] = useState(false);
  const ready = contact.online && !!contact.native_chat && !contact.changed;
  async function shake() {
    setPending(true);
    fail("");
    try {
      await useSession.getState().shake(contact.key);
    } catch (e) {
      fail(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <Button
      size="icon"
      variant="ghost"
      title="振屏"
      aria-label="振屏"
      disabled={!ready || pending}
      onClick={() => void shake()}
    >
      <Vibrate />
    </Button>
  );
}
