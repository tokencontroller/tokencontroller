import { useMutation } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import type { Contract } from "@/api/contract";
import { api } from "@/api/endpoints";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Field, FormError, Input, Select } from "@/components/ui/form";
import { Segmented } from "@/components/ui/tabs";
import { notify } from "@/components/ui/toast";
import { refreshAll } from "@/lib/queries";

// Docs: Bills > A Claude sign-in's contract. Claude Code signed in to a
// Claude organization brings a contract of that sign-in's own, such as
// anthropic-85249816. Messages sent with an API key never fall back onto it.
// An org manager names it, or says which contract it really is.
export function SignInContract({ contract: c, contracts }: { contract: Contract; contracts: Contract[] }): ReactNode {
  return (
    <span className="mt-1 flex flex-wrap items-center gap-2">
      <Badge>Claude sign-in</Badge>
      <NameOrSend contract={c} contracts={contracts} />
    </span>
  );
}

/** The button that opens the dialog to name a sign-in's contract or send it to another, also on the Overview. */
export function NameOrSend({ contract: c, contracts, label = "Name or send it", variant = "ghost" }: { contract: Contract; contracts: Contract[]; label?: string; variant?: "ghost" | "secondary" | "primary" }): ReactNode {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button size="sm" variant={variant} onClick={() => setOpen(true)}>{label}</Button>
      {open ? <SignInDialog contract={c} contracts={contracts} onClose={() => setOpen(false)} /> : null}
    </>
  );
}

function SignInDialog({ contract: c, contracts, onClose }: { contract: Contract; contracts: Contract[]; onClose: () => void }) {
  const others = contracts.filter((o) => o.provider === c.provider && o.key !== c.key && !o.signed_in);
  const [mode, setMode] = useState<"send" | "keep">(others.length ? "send" : "keep");
  const [to, setTo] = useState(others.find((o) => o.kind === "flat")?.key ?? others[0]?.key ?? "");
  const [title, setTitle] = useState(c.title ?? "");
  const save = useMutation({
    mutationFn: async () => {
      if (mode === "send") await api.sendSignIn(c.key, to);
      else await api.addTagValue("contract", { key: c.key, title: title.trim() || null });
    },
    onSuccess: async () => {
      await refreshAll();
      notify(mode === "send" ? `Its messages are under ${to} now` : "Contract named", mode === "send" ? "A rule on this Claude sign-in under Rules does it; remove the rule to undo." : (title.trim() || c.key));
      onClose();
    },
  });
  const short = c.key.replace(/^anthropic-/, "");
  return (
    <Dialog open onOpenChange={(next) => { if (!next) onClose(); }} title={c.title ?? c.key} description={`Claude Code signed in to a Claude organization whose id starts with ${short} brought this contract. Messages sent with an API key never land on it.`}>
      <form className="flex flex-col gap-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
        <Segmented label="This sign-in is" value={mode} onValueChange={setMode} options={[{ value: "send", label: "Another contract" }, { value: "keep", label: "A contract of its own" }]} />
        {mode === "send" ? (
          others.length ? (
            <Field label="Its messages belong to" hint="Such as the seat plan you typed in. Its messages move there, also before the cutoff.">
              <Select value={to} onChange={(e) => setTo(e.target.value)}>
                {others.map((o) => <option key={o.key} value={o.key}>{o.title ? `${o.title} (${o.key})` : o.key}</option>)}
              </Select>
            </Field>
          ) : (
            <p className="text-small text-muted">There is no other {c.provider} contract yet. Add the bill of your plan first, then come back.</p>
          )
        ) : (
          <Field label="Name" hint="The key stays the same.">
            <Input value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Such as Claude Max of the design team" />
          </Field>
        )}
        <FormError error={save.error} />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={save.isPending || (mode === "send" ? !to : !title.trim())}>Save</Button>
        </div>
      </form>
    </Dialog>
  );
}
