import { contactApi } from "@/api/contacts";
import { preloadable } from "@/lib/preload";
import { memo, Suspense, useState, type ReactNode } from "react";
import { UserRoundPen, Pin, Star } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import type { Contact, Details } from "@/types/session";
import {
  displayEndpoint,
  displayName,
  nativeStatus,
  useSession,
} from "@/stores/session";
import { avatarTone } from "@/stores/appearance";
import { categories, department, directoryContacts } from "./contactDirectory";

const ImagePolicy = preloadable(
  async () => (await import("@/features/chat/ImagePolicy")).ImagePolicy,
);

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
      const image = await contactApi.avatar({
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

export function ContactEditor({
  person,
  children,
  label = "联系人资料",
}: {
  person: Contact;
  /** The trigger's face: the chat header passes the avatar. */
  children?: ReactNode;
  /** Accessible name; null when the face is visible text that names it. */
  label?: string | null;
}) {
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState(empty);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [policy, setPolicy] = useState(false);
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
      <button
        type="button"
        className="contact-trigger"
        aria-label={label ?? undefined}
        title={label ?? "编辑备注"}
        onClick={() => {
          setValues(person.details ?? empty);
          setError("");
          setOpen(true);
        }}
      >
        {children ?? <UserRoundPen />}
      </button>
      <Dialog
        open={open}
        onOpenChange={(value) => {
          if (!pending) setOpen(value);
        }}
      >
        <DialogContent className="contact-editor">
          <DialogTitle className="sr-only">联系人资料</DialogTitle>
          <DialogDescription className="sr-only">
            备注和分组仅在本机显示。
          </DialogDescription>
          {/* Design: 联系人详情 — a centered identity over one detail card. */}
          <div className="contact-identity">
            <span
              className="contact-face"
              data-tone={avatarTone(displayName(person))}
            >
              {hasPhoto ? (
                <ProfilePhoto key={person.key} person={person} />
              ) : (
                Array.from(person.nick)[0]
              )}
              <i data-active={person.online} />
            </span>
            <strong title={person.nick}>{person.nick}</strong>
            {info?.signature && (
              <p className="native-signature" title={info.signature}>
                {info.signature}
              </p>
            )}
            <span
              className="native-presence"
              data-presence={status ? info?.status : person.online ? "" : "off"}
            >
              {status || (person.online ? "在线" : "离线")}
            </span>
          </div>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void save();
            }}
          >
            <dl className="contact-details">
              {department(person) && (
                <>
                  <dt>部门</dt>
                  <dd className="break-all">{department(person)}</dd>
                </>
              )}
              {person.host && (
                <>
                  <dt>设备</dt>
                  <dd className="truncate" title={person.host}>
                    {person.host}
                  </dd>
                </>
              )}
              <dt>地址</dt>
              <dd className="tabular-nums">
                {person.key === "local:echo"
                  ? "本机测试"
                  : displayEndpoint(person)}
              </dd>
              {!person.online && !!person.lastSeen && (
                <>
                  <dt>最近在线</dt>
                  <dd>
                    {new Date(person.lastSeen).toLocaleString("zh-CN", {
                      hour12: false,
                    })}
                  </dd>
                </>
              )}
              {person.nwt_uid && (
                <>
                  <dt>图片</dt>
                  <dd>
                    <button
                      type="button"
                      className="contact-link"
                      onClick={() => {
                        setOpen(false);
                        setPolicy(true);
                      }}
                    >
                      图片自动接收
                    </button>
                  </dd>
                </>
              )}
              <dt>
                <label htmlFor="alias">备注名</label>
              </dt>
              <dd>
                <Input
                  id="alias"
                  placeholder="添加备注"
                  maxLength={32}
                  value={values.alias}
                  onChange={(e) =>
                    setValues({ ...values, alias: e.target.value })
                  }
                />
              </dd>
              <dt>
                <label htmlFor="category">分组</label>
              </dt>
              <dd>
                <Input
                  id="category"
                  list="categories"
                  placeholder="未分组"
                  maxLength={32}
                  value={values.category}
                  onChange={(e) =>
                    setValues({ ...values, category: e.target.value })
                  }
                />
                <CategorySuggestions />
              </dd>
            </dl>
            <div className="contact-toggles">
              <button
                type="button"
                aria-pressed={values.favorite}
                onClick={() =>
                  setValues({ ...values, favorite: !values.favorite })
                }
              >
                <Star />
                收藏联系人
              </button>
              <button
                type="button"
                aria-pressed={values.pinned}
                onClick={() => setValues({ ...values, pinned: !values.pinned })}
              >
                <Pin />
                置顶会话
              </button>
            </div>
            {error && (
              <p role="alert" className="text-destructive">
                {error}
              </p>
            )}
            <Button type="submit" className="contact-save" disabled={pending}>
              保存资料
            </Button>
          </form>
        </DialogContent>
      </Dialog>
      {policy && person.nwt_uid && (
        <Suspense fallback={null}>
          <ImagePolicy
            thread={person.key}
            scope={person.nwt_uid}
            close={() => setPolicy(false)}
          />
        </Suspense>
      )}
    </>
  );
}

/** Design: 联系人 — the contact's page in the main area of the contacts tab. */
export function ContactPage({
  person,
  message,
  sendFile,
}: {
  person: Contact;
  message: () => void;
  sendFile: () => void;
}) {
  const info = person.native_info;
  const status = nativeStatus(person);
  const alias = person.details?.alias;
  return (
    <article className="contact-page" aria-label={displayName(person)}>
      <div className="contact-identity">
        <span
          className="contact-face"
          data-tone={avatarTone(displayName(person))}
        >
          {Array.from(person.nick)[0]}
          <i data-active={person.online} />
        </span>
        <h2 title={person.nick}>{displayName(person)}</h2>
        {info?.signature && (
          <p className="native-signature" title={info.signature}>
            {info.signature}
          </p>
        )}
        <span
          className="native-presence"
          data-presence={status ? info?.status : person.online ? "" : "off"}
        >
          {status || (person.online ? "在线" : "离线")}
        </span>
      </div>
      <div className="contact-actions">
        <Button onClick={message}>发消息</Button>
        <Button variant="secondary" onClick={sendFile}>
          发文件
        </Button>
      </div>
      <dl className="contact-details">
        {department(person) && (
          <>
            <dt>部门</dt>
            <dd className="break-all">{department(person)}</dd>
          </>
        )}
        {person.host && (
          <>
            <dt>设备</dt>
            <dd className="truncate" title={person.host}>
              {person.host}
            </dd>
          </>
        )}
        <dt>地址</dt>
        <dd className="tabular-nums">
          {person.key === "local:echo" ? "本机测试" : displayEndpoint(person)}
        </dd>
        <dt>备注</dt>
        <dd>
          <ContactEditor person={person} label={null}>
            <span data-empty={!alias}>{alias || "添加备注"}</span>
          </ContactEditor>
        </dd>
      </dl>
    </article>
  );
}
