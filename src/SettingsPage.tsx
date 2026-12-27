import {
  createContext,
  useContext,
  useId,
  useLayoutEffect,
  type ReactNode,
} from "react";
import { ArrowLeft } from "lucide-react";
import { Button } from "@/components/ui/button";

// Keep category navigation subject to the same save guard as the back button.
export const SettingsNavigation = createContext<(busy: boolean) => void>(
  () => {},
);

export function SettingsPage({
  title,
  back,
  backLabel = "返回设置",
  busy = false,
  actions,
  children,
  className = "",
}: {
  title: string;
  back?: () => void;
  backLabel?: string;
  busy?: boolean;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  const id = useId();
  const setBusy = useContext(SettingsNavigation);
  useLayoutEffect(() => {
    if (!busy) return;
    setBusy(true);
    return () => setBusy(false);
  }, [busy, setBusy]);
  return (
    <div className={`preferences-page ${className}`}>
      <div className="preferences-heading">
        {back && (
          <Button
            variant="ghost"
            size="icon-sm"
            title={backLabel}
            aria-label={backLabel}
            onClick={back}
            disabled={busy}
          >
            <ArrowLeft />
          </Button>
        )}
        <h3 id={id} className="mr-auto truncate">
          {title}
        </h3>
        {actions}
      </div>
      <div
        className="preferences-content"
        role="region"
        aria-labelledby={id}
        key={title}
      >
        {children}
      </div>
    </div>
  );
}
