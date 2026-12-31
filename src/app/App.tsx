import { Titlebar } from "./Titlebar";
import { preloadable, preloadSplitModules } from "@/lib/preload";
import { isMac } from "@/lib/platform";
import { isTauri } from "@tauri-apps/api/core";
import { Suspense, useState, useEffect, useRef } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import { Contacts } from "@/features/contacts/Contacts";
import { ListDivider } from "@/components/shared/PaneControls";
import { useSession, useView } from "@/stores/session";

import { SelfCard } from "./SelfCard";
import { Welcome } from "./Welcome";
import { UpdateBanner, useStartupUpdateCheck } from "./UpdateBanner";
import { SideTabs, SideTools, type ListTab } from "./SideNav";

const Conversation = preloadable(
  async () => (await import("@/features/chat/Conversation")).Conversation,
);
const Preferences = preloadable(
  async () => (await import("@/features/settings/Preferences")).Preferences,
);
const Library = preloadable(
  async () => (await import("@/features/history/Library")).Library,
);
const Transfers = preloadable(
  async () => (await import("@/features/transfers/TransferCenter")).default,
);

// Windows draws its own title bar; macOS keeps the system traffic lights.
const frameless = !isMac && isTauri();
if (frameless) document.documentElement.dataset.titlebar = "";

export function App() {
  const [modal, setModal] = useState<
    "settings" | "addresses" | "transfers" | "search" | "stars" | null
  >(null);
  const fileOpener = useRef<HTMLElement | null>(null);
  const [recoveryOnly, setRecoveryOnly] = useState(false);
  function showTransfers(key: string, recovery = false) {
    const focused = document.activeElement;
    fileOpener.current =
      focused instanceof HTMLElement && focused !== document.body
        ? focused
        : null;
    fileOpener.current?.blur();
    setFileKey(key);
    setRecoveryOnly(recovery);
    setModal("transfers");
  }
  const [fileKey, setFileKey] = useState("");
  const [drawer, setDrawer] = useState(false);
  function locate(key: string, id: number) {
    setModal(null);
    setDrawer(false);
    void useView.getState().locate(key, id);
  }
  const selected = useView((s) => s.selected);
  const contact = useSession((s) => s.peers[selected]);
  const tab = useView((s) => s.tab);
  const unreadJump = useView((s) => s.unreadJump);
  const error = useSession((s) => s.error);
  // Fetch dialogs and pages after the first screen, so first opens are instant.
  useEffect(preloadSplitModules, []);
  useStartupUpdateCheck();
  useEffect(() => {
    const shortcut = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (!document.querySelector('[role="dialog"]:not([data-closed])'))
          setModal("search");
      }
    };
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, []);
  // Keep rendering the last page while the dialog plays its close
  // animation; clearing it at once collapses the popup to an empty box.
  const [shown, setShown] = useState(modal);
  if (modal && modal !== shown) setShown(modal);
  const view = modal ?? shown;
  const library = view === "search" || view === "stars";
  const settings = view === "settings" || view === "addresses";
  function show(next: ListTab) {
    useView.setState({ tab: next });
    if (window.matchMedia("(max-width: 700px)").matches)
      setDrawer(!drawer || tab !== next);
    else if (tab === next)
      document.querySelector<HTMLInputElement>(".searchbox input")?.focus();
  }
  function choose(key: string) {
    useView.getState().select(key);
    setDrawer(false);
  }
  const linked = useSession((s) => !!s.mode && !s.waiting);
  return (
    <>
      {frameless && <Titlebar />}
      <div
        className="layout"
        // Narrow windows show one pane: the chat, the connection state while
        // offline, otherwise the list.
        data-view={contact ? "chat" : linked ? "list" : "home"}
      >
        {drawer && (
          <button
            className="backdrop"
            aria-label="收起联系人"
            onClick={() => setDrawer(false)}
          />
        )}
        <div className="list-pane">
          <Contacts
            key={tab + unreadJump}
            open={drawer}
            onSelect={choose}
            onAdd={() => setModal("addresses")}
            onSearch={() => setModal("search")}
            profile={<SelfCard open={() => setModal("settings")} />}
            tabs={<SideTabs tab={tab} show={show} />}
            tools={
              <SideTools
                modal={modal}
                settings={settings}
                open={setModal}
                showTransfers={() => showTransfers("")}
                onJump={() => setDrawer(false)}
              />
            }
          />
          <ListDivider />
        </div>
        <main>
          {contact ? (
            <Suspense
              fallback={
                <span
                  role="status"
                  className="m-auto text-sm text-muted-foreground"
                >
                  加载中…
                </span>
              }
            >
              <Conversation
                key={contact.key + ":" + unreadJump}
                contact={contact}
                onBack={() => choose("")}
                onFiles={(recovery) => showTransfers(contact.key, recovery)}
                covered={!!modal || drawer}
              />
            </Suspense>
          ) : (
            <>
              <h1>uTalk</h1>
              <Welcome settings={() => setModal("settings")} />
            </>
          )}
          {error && (
            <div role="alert">
              {error}
              <Button
                size="icon-sm"
                variant="ghost"
                aria-label="关闭提示"
                onClick={() => useSession.setState({ error: "" })}
              >
                <X />
              </Button>
            </div>
          )}
          <UpdateBanner />
        </main>
        <Dialog
          open={!!modal}
          onOpenChange={(v) => {
            if (!v) setModal(null);
          }}
          onOpenChangeComplete={(v) => {
            if (!v) setShown(null);
          }}
        >
          <DialogContent
            finalFocus={view === "transfers" ? fileOpener : undefined}
            // The search palette closes with Esc; the others carry ×.
            showCloseButton={view !== "search" && !settings}
            className={
              library
                ? "library-dialog"
                : view === "transfers"
                  ? "transfer-dialog"
                  : settings
                    ? "settings-dialog preferences-dialog"
                    : ""
            }
          >
            {library ? (
              <Suspense fallback={<span role="status">加载中…</span>}>
                <Library
                  starred={view === "stars"}
                  open={(key, id) => {
                    setModal(null);
                    setDrawer(false);
                    if (id) void useView.getState().locate(key, id);
                    else choose(key);
                  }}
                />
              </Suspense>
            ) : view === "transfers" ? (
              <Suspense fallback={null}>
                <Transfers thread={fileKey} recovery={recoveryOnly} />
              </Suspense>
            ) : settings ? (
              <Suspense fallback={<span role="status">加载中…</span>}>
                <Preferences
                  addContact={view === "addresses"}
                  locate={locate}
                />
              </Suspense>
            ) : null}
          </DialogContent>
        </Dialog>
      </div>
    </>
  );
}
