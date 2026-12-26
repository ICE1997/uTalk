import { useState } from "react";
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
import {
  department,
  useSession,
  type Contact,
  type Details,
  categories,
} from "./session";

const empty: Details = {
  alias: "",
  category: "",
  favorite: false,
  pinned: false,
};

export function ContactEditor({ person }: { person: Contact }) {
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState(empty);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const { edit, peers } = useSession();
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
        <DialogContent className="contact-editor">
          <DialogHeader>
            <DialogTitle>联系人资料</DialogTitle>
            <DialogDescription>备注和分组仅在本机显示。</DialogDescription>
          </DialogHeader>
          <div className="contact-identity">
            <span className="avatar">{Array.from(person.nick)[0]}</span>
            <div className="min-w-0">
              <strong className="block truncate" title={person.nick}>
                {person.nick}
              </strong>
              <small className="block truncate" title={person.host}>
                {person.host && person.host + " · "}
                {person.key === "local:echo" ? "本机测试" : person.addr}
              </small>
              {department(person) && (
                <small className="block break-all">
                  部门 · {department(person)}
                </small>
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
            <datalist id="categories">
              {categories(peers).map((name) => (
                <option value={name} key={name} />
              ))}
            </datalist>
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
