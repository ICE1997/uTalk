import { EyeOff } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useSession } from "@/stores/session";
import type { Contact } from "@/types/session";

/** 密聊 toggle for a 内网通 contact that supports it; off when the thread is left. */
export function SecretButton({ contact }: { contact: Contact }) {
  const on = useSession((s) => !!s.secretOn[contact.key]);
  const ready =
    contact.online &&
    !!contact.native_chat &&
    !contact.changed &&
    !!contact.native_info?.hide_record;
  if (!ready) return null;
  return (
    <Button
      size="icon"
      variant="ghost"
      className="secret-toggle"
      title={on ? "关闭密聊" : "密聊：消息不保存"}
      aria-label="密聊"
      aria-pressed={on}
      onClick={() => useSession.getState().secretMode(contact.key, !on)}
    >
      <EyeOff />
    </Button>
  );
}
