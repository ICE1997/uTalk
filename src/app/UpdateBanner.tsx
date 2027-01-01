import { useEffect } from "react";
import { X } from "lucide-react";
import { isTauri } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { settingsApi } from "@/api/settings";
import { useUpdate } from "@/stores/update";

/** Check once, a while after startup, unless turned off in 桌面与文件. */
export function useStartupUpdateCheck() {
  useEffect(() => {
    if (!isTauri()) return;
    const timer = setTimeout(() => {
      settingsApi
        .desktop()
        .then((s) => {
          if (s.checkUpdates) void useUpdate.getState().check(true);
        })
        .catch(() => {});
    }, 10_000);
    return () => clearTimeout(timer);
  }, []);
}

export function UpdateBanner() {
  const { version, manual, dismissed, percent, error, install } = useUpdate();
  if (!version || dismissed) return null;
  return (
    <div className="update-banner" role="status">
      {percent !== null ? (
        <span>
          正在下载 uTalk {version}… {percent}%
        </span>
      ) : (
        <>
          <span>{error || "uTalk " + version + " 可更新"}</span>
          <Button size="sm" onClick={() => void install()}>
            {manual ? "下载" : "更新"}
          </Button>
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label="关闭更新提示"
            onClick={() => useUpdate.setState({ dismissed: true })}
          >
            <X />
          </Button>
        </>
      )}
    </div>
  );
}
