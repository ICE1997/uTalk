import { useState } from "react";
import { Megaphone, UserRoundPlus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { RoomForm } from "./RoomForm";

export function GroupButtons({ open }: { open: (key: string) => void }) {
  const [action, setAction] = useState<"batch" | "create" | null>(null);
  return (
    <div className="flex gap-1">
      <Button
        aria-label="群发消息"
        title="群发消息"
        variant="outline"
        size="icon"
        onClick={() => setAction("batch")}
      >
        <Megaphone />
      </Button>
      <Button
        aria-label="创建群聊"
        title="创建群聊"
        size="icon"
        onClick={() => setAction("create")}
      >
        <UserRoundPlus />
      </Button>
      {action && (
        <RoomForm
          batch={action === "batch"}
          close={() => setAction(null)}
          open={open}
        />
      )}
    </div>
  );
}

export { RoomForm };
export { RoomPanel } from "./RoomPanel";
export { MemberPicker } from "./RoomMembers";
export { DeliveryInfo } from "./DeliveryInfo";
