import { useMutation, useQuery } from "@tanstack/react-query";
import { useEffect, useState, type ReactNode } from "react";
import { ApiError } from "@/api/client";
import type { PriceConnection, PriceGroup } from "@/api/contract";
import { api } from "@/api/endpoints";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Empty, Note, Section } from "@/components/ui/display";
import { Field, FormError, Input, Select } from "@/components/ui/form";
import { DataTable } from "@/components/ui/table";
import { notify } from "@/components/ui/toast";
import { formatDate, formatDateTime, kindName } from "@/lib/format";
import { refreshAll, useAttributes } from "@/lib/queries";

const DEFAULT_GROUP = "default";

// Connecting, mapping and Import now queue a read that runs within a minute.
// Until then the connection is read every 5 seconds, so its groups and the
// new rows show without a reload.
let watchUntil = 0;
async function watchImport(): Promise<void> {
  watchUntil = Date.now() + 120_000;
  await refreshAll();
}

/** A group as people know it: Anthropic's API gives ids only, so the short id. */
function groupName(id: string): string {
  return id === DEFAULT_GROUP ? "Everyone else" : `Group …${id.slice(-6)}`;
}

function rates(g: PriceGroup): ReactNode {
  if (!g.has_pricing) return <span className="text-muted">no modelPricing</span>;
  return (
    <span className="flex flex-col gap-0.5">
      {g.multiplier ? <span>All Claude models × {g.multiplier}</span> : null}
      {g.overrides.map((o) => (
        <span key={o.model} className="text-caption">
          <span className="font-mono">{o.model}</span> in {o.input} · out {o.output} · cache read {o.cache_read} · cache write {o.cache_write}
        </span>
      ))}
    </span>
  );
}

// Docs: Price table > From Claude Code's managed settings. Org managers
// connect an Admin API key; each RBAC group maps to an attribute value, and
// its rates become imported rows of the contract. Rows entered by hand win
// and show as clashes.
export function ClaudeCodePrices(): ReactNode {
  const connections = useQuery({
    queryKey: ["price-connections"],
    queryFn: api.priceConnections,
    retry: false,
    refetchInterval: () => (Date.now() < watchUntil ? 5_000 : false),
  });
  // A finished read brings new rows and clashes: refresh what shows them.
  const lastImport = connections.data?.[0]?.last_import_at;
  useEffect(() => {
    if (lastImport) void refreshAll();
  }, [lastImport]);
  const [connecting, setConnecting] = useState(false);
  const run = useMutation({ mutationFn: api.importPrices, onSuccess: async () => { await watchImport(); notify("Import started"); } });
  const disconnect = useMutation({ mutationFn: api.disconnectPrices, onSuccess: refreshAll });
  // Only org managers see connections.
  if (connections.error instanceof ApiError && connections.error.status === 403) return null;
  const connection = connections.data?.[0];
  return (
    <Section
      title="Claude Code prices"
      flush={Boolean(connection)}
      hint="The rates your Claude Enterprise admins set in Claude Code's managed settings, imported once a day as rows of your Claude contract. Your own rows win."
      actions={
        connection ? (
          <span className="flex gap-2">
            <Button size="sm" onClick={() => run.mutate(connection.id)}>Import now</Button>
            <Button size="sm" variant="danger" onClick={() => disconnect.mutate(connection.id)}>Disconnect</Button>
          </span>
        ) : (
          <Button size="sm" onClick={() => setConnecting(true)}>Connect Claude Code prices</Button>
        )
      }
    >
      <ConnectPricesDialog open={connecting} onOpenChange={setConnecting} />
      {connection ? <Connected connection={connection} /> : <Empty title="Not connected.">On a Claude Enterprise plan, connect an Admin API key so sessions cost what developers saw in Claude Code.</Empty>}
      <FormError error={run.error ?? disconnect.error} />
    </Section>
  );
}

function Connected({ connection: c }: { connection: PriceConnection }): ReactNode {
  const attributes = useAttributes();
  const values = attributes.data?.find((n) => n.name === c.attribute_name)?.values ?? [];
  const map = useMutation({
    mutationFn: ({ group, key }: { group: string; key: string | null }) => api.mapPriceGroup(c.id, group, key),
    onSuccess: async () => {
      await watchImport();
      notify("Saved", "The group imports with its next read, within a minute.");
    },
  });
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 pt-3 text-small">
        <span>Key <span className="font-mono">{c.key_hint}</span></span>
        <span>Contract <Badge tone="accent">{c.contract}</Badge></span>
        <span>Groups by <span className="font-medium">{c.attribute_name}</span></span>
        <Badge tone={c.status === "ok" ? "posted" : "exception"}>{c.status === "ok" ? "ok" : "failing"}</Badge>
        <span className="text-muted">{c.last_import_at ? `Read ${formatDateTime(c.last_import_at)}` : "Not read yet"}</span>
      </div>
      {c.message ? <div className="px-4"><Note tone="exception">{c.message}</Note></div> : null}
      {c.mode === "organization" ? (
        <div className="px-4">
          <Note>Your organization gives everyone one organization-wide configuration, which Anthropic's API does not share. Switch to group-based configurations in claude.ai to import; a catch-all with your rates is enough.</Note>
        </div>
      ) : null}
      {c.groups.length ? (
        <DataTable
          caption="Groups in Claude Code's managed settings"
          stack
          rows={c.groups}
          rowKey={(g) => g.group_id}
          columns={[
            {
              key: "group",
              header: "Group",
              cell: (g) => (
                <span className="flex flex-col">
                  <span className="font-medium">{groupName(g.group_id)}</span>
                  {g.status === "active" ? null : <span className="text-caption text-exception">{g.status}: not imported</span>}
                  {g.settings_updated_at ? <span className="text-caption text-muted">changed {formatDate(g.settings_updated_at)}</span> : null}
                </span>
              ),
            },
            { key: "rates", header: "Rates", cell: rates },
            {
              key: "who",
              header: `Who (${c.attribute_name})`,
              cell: (g) =>
                g.group_id === DEFAULT_GROUP ? (
                  <span className="text-muted">everyone not in a group</span>
                ) : (
                  <span className="flex flex-col gap-1">
                    <Select
                      aria-label={`${c.attribute_name} for ${groupName(g.group_id)}`}
                      value={g.attribute_key ?? ""}
                      onChange={(e) => map.mutate({ group: g.group_id, key: e.target.value || null })}
                    >
                      <option value="">Pick a value: not imported yet</option>
                      {values.map((v) => (
                        <option key={v.key} value={v.key}>{v.title ? `${v.title} (${v.key})` : v.key}</option>
                      ))}
                    </Select>
                    {g.attribute_key ? <span className="text-caption text-muted">{g.people === 1 ? "1 person" : `${String(g.people)} people`} today</span> : null}
                  </span>
                ),
            },
          ]}
        />
      ) : null}
      {c.clashes.length ? (
        <div className="flex flex-col gap-2">
          <p className="px-4 text-small font-medium">Clashes: your own rows win, so these rates were not imported</p>
          <DataTable
            caption="Clashes with your own rows"
            stack
            rows={c.clashes}
            rowKey={(x) => `${x.group}|${x.model}|${x.kind}`}
            columns={[
              { key: "group", header: "Group", cell: (x) => groupName(x.group) },
              { key: "model", header: "Model", cell: (x) => <span className="font-mono text-small">{x.model}</span> },
              { key: "kind", header: "Kind", cell: (x) => kindName(x.kind) },
              { key: "imported", header: "Claude Code", align: "right", cell: (x) => <span className="num">{x.imported}</span> },
              { key: "yours", header: "Your row", align: "right", cell: (x) => <span className="num font-medium">{x.yours}</span> },
            ]}
          />
        </div>
      ) : null}
      <FormError error={map.error} />
    </div>
  );
}

function ConnectPricesDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const contracts = useQuery({ queryKey: ["contracts"], queryFn: api.contracts });
  const attributes = useAttributes();
  const anthropic = (contracts.data ?? []).filter((c) => c.provider === "anthropic");
  const [key, setKey] = useState("");
  const [contract, setContract] = useState("");
  const [attribute, setAttribute] = useState("team");
  const chosen = contract || anthropic[0]?.key || "";
  const connect = useMutation({
    mutationFn: () => api.connectPrices({ key, contract: chosen, attribute_name: attribute }),
    onSuccess: async () => {
      await watchImport();
      setKey("");
      onOpenChange(false);
      notify("Connected", "The first read starts within a minute.");
    },
  });
  return (
    <Dialog open={open} onOpenChange={onOpenChange} title="Connect Claude Code prices" description="Claude Enterprise only. Your primary owner creates the key in claude.ai under Organization settings, API, with the read:claude_code_managed_settings scope.">
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          connect.mutate();
        }}
      >
        <Field label="Admin API key">
          <Input type="password" value={key} onChange={(e) => setKey(e.target.value)} />
        </Field>
        <Field label="Contract" hint="The one your Claude Code sessions run under">
          <Select value={chosen} onChange={(e) => setContract(e.target.value)}>
            {anthropic.map((c) => (
              <option key={c.key} value={c.key}>{c.title ? `${c.title} (${c.key})` : c.key}</option>
            ))}
          </Select>
        </Field>
        <Field label="Who is in which group" hint="An attribute: you pick a value for each group next">
          <Select value={attribute} onChange={(e) => setAttribute(e.target.value)}>
            {(attributes.data ?? []).map((n) => (
              <option key={n.name} value={n.name}>{n.name}</option>
            ))}
          </Select>
        </Field>
        <FormError error={connect.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={() => onOpenChange(false)}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={!key || !chosen || connect.isPending}>Connect</Button>
        </div>
      </form>
    </Dialog>
  );
}
