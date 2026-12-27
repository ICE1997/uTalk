import { memo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { UserRoundPen, Pin, Star } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import type { Contact, Details } from "@/types/session";
import { displayEndpoint, nativeStatus, useSession } from "@/stores/session";
import { categories, department, directoryContacts } from "./contactDirectory";

const empty: Details = {
  alias: "",
  category: "",
  favorite: false,
  pinned: false,
};

function ProfilePhoto({ person }: { person: Contact }) {
  const [state, setState] = useState<"idle" | "loading" | "failed" | "ready">(
    "idle",
  );
  const [src, setSrc] = useState("");
  const device = person.nwt_uid;
  async function load() {
    if (!device || state === "loading") return;
    setState("loading");
    try {
      const image = await invoke<string>("native_avatar", {
        addr: person.addr,
        device,
      });
      setSrc(image);
      setState("ready");
    } catch {
      setState("failed");
    }
  }
  return (
    <div className="native-photo">
      {state === "ready" ? (
        <img
          className="avatar"
          src={src}
          alt={person.nick + "的头像"}
          onError={() => setState("failed")}
        />
      ) : (
        <span className="avatar">{Array.from(person.nick)[0]}</span>
      )}
      {state !== "ready" && (
        <button
          className="load-photo"
          type="button"
          disabled={state === "loading"}
          onClick={load}
          title={
            state === "failed"
              ? "头像暂时不可用，点击重试"
              : "从对方设备获取头像"
          }
        >
          {state === "loading"
            ? "加载中…"
            : state === "failed"
              ? "重试头像"
              : "查看头像"}
        </button>
      )}
    </div>
  );
}
// Do not walk the full directory when this dialog is closed or on every
// keystroke in an unrelated input.
const CategorySuggestions = memo(function CategorySuggestions() {
  const peers = useSession((s) => s.peers);
  return (
    <datalist id="categories">
      {categories(directoryContacts(peers)).map((name) => (
        <option value={name} key={name} />
      ))}
    </datalist>
  );
});

export function ContactEditor({ person }: { person: Contact }) {
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState(empty);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const edit = useSession((s) => s.edit);
  const status = nativeStatus(person);
  const info = person.native_info;
  const hasPhoto =
    person.online &&
    !person.changed &&
    person.native_profile &&
    person.native_file_port &&
    person.nwt_uid &&
    info?.custom_avatar;
  async function save() {
    if (pending) return;
    setPending(true);
    try {
      await edit(person.key, values);
      setOpen(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <Button
        size="icon"
        variant="ghost"
        aria-label="联系人资料"
        title="备注、分组和置顶"
        onClick={() => {
          setValues(person.details ?? empty);
          setError("");
          setOpen(true);
        }}
      >
        <UserRoundPen />
      </Button>
      <Dialog
        open={open}
        onOpenChange={(value) => {
          if (!pending) setOpen(value);
        }}
      >
        <DialogContent className="contact-editor side-sheet">
          <DialogHeader>
            <DialogTitle>联系人资料</DialogTitle>
            <DialogDescription>备注和分组仅在本机显示。</DialogDescription>
          </DialogHeader>
          <div className="contact-identity">
            {hasPhoto ? (
              <ProfilePhoto key={person.key} person={person} />
            ) : (
              <span className="avatar">{Array.from(person.nick)[0]}</span>
            )}
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <strong className="truncate" title={person.nick}>
                  {person.nick}
                </strong>
                {status && (
                  <span
                    className="native-presence"
                    data-presence={info?.status}
                  >
                    {status}
                  </span>
                )}
              </div>
              <small className="block truncate" title={person.host}>
                {person.host && person.host + " · "}
                {person.key === "local:echo"
                  ? "本机测试"
                  : displayEndpoint(person)}
              </small>
              {!person.online && !!person.lastSeen && (
                <small className="block">
                  最近在线 ·{" "}
                  {new Date(person.lastSeen).toLocaleString("zh-CN", {
                    hour12: false,
                  })}
                </small>
              )}
              {department(person) && (
                <small className="block break-all">
                  部门 · {department(person)}
                </small>
              )}
              {info?.signature && (
                <p className="native-signature" title={info.signature}>
                  {info.signature}
                </p>
              )}
            </div>
          </div>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void save();
            }}
          >
            <label htmlFor="alias">备注名</label>
            <Input
              id="alias"
              placeholder={person.nick}
              maxLength={32}
              value={values.alias}
              onChange={(e) => setValues({ ...values, alias: e.target.value })}
            />
            <label htmlFor="category">分组</label>
            <Input
              id="category"
              list="categories"
              placeholder="选择或输入分组名称"
              maxLength={32}
              value={values.category}
              onChange={(e) =>
                setValues({ ...values, category: e.target.value })
              }
            />
            <CategorySuggestions />
            <div className="flex gap-2 mt-2">
              <Button
                type="button"
                className="flex-1"
                variant="outline"
                aria-pressed={values.favorite}
                onClick={() =>
                  setValues({ ...values, favorite: !values.favorite })
                }
              >
                <Star />
                收藏联系人
              </Button>
              <Button
                type="button"
                className="flex-1"
                variant="outline"
                aria-pressed={values.pinned}
                onClick={() => setValues({ ...values, pinned: !values.pinned })}
              >
                <Pin />
                置顶会话
              </Button>
            </div>
            {error && (
              <p role="alert" className="text-destructive">
                {error}
              </p>
            )}
            <div className="flex justify-between mt-3">
              <Button
                type="button"
                variant="ghost"
                onClick={() => setValues(empty)}
              >
                重置
              </Button>
              <Button type="submit" disabled={pending}>
                保存资料
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
    </>
  );
}
