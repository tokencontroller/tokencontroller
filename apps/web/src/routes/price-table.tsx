import { useMutation, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import type { PriceRow } from "@/api/contract";
import { api } from "@/api/endpoints";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Empty, ErrorBox, Loading, PageHeader, Section } from "@/components/ui/display";
import { Field, FormError, Input, Select } from "@/components/ui/form";
import { DataTable } from "@/components/ui/table";
import { notify } from "@/components/ui/toast";
import { formatDateTime, formatTokens, kindName } from "@/lib/format";
import { refreshAll, usePersonName } from "@/lib/queries";
import { today } from "@/lib/today";
import { ClaudeCodePrices } from "@/components/claude-code-prices";

/**
 * The kinds offered when adding a row. A kind is an open name: the first four
 * are always columns, any other kind when a row has it.
 */
const kinds = ["input", "output", "cache_read", "cache_write", "cache_write_5m", "cache_write_1h"];

/** The rows of one model with one source, contract and valid-from day, by token kind. */
interface ModelRow {
  id: string;
  provider: string;
  model: string;
  contract: string | null;
  attribute: string | null;
  valid_from: string;
  source: string;
  rows: PriceRow[];
}

function byModel(rows: PriceRow[]): ModelRow[] {
  const out = new Map<string, ModelRow>();
  for (const r of rows) {
    const id = [r.provider, r.model, r.contract ?? "", r.attribute ?? "", r.valid_from, r.source].join("|");
    const group = out.get(id) ?? { id, provider: r.provider, model: r.model, contract: r.contract ?? null, attribute: r.attribute ?? null, valid_from: r.valid_from, source: r.source, rows: [] };
    group.rows.push(r);
    out.set(id, group);
  }
  return [...out.values()].sort((a, b) => a.provider.localeCompare(b.provider) || a.model.localeCompare(b.model) || a.valid_from.localeCompare(b.valid_from));
}

/** Rows shown at once; a search or a provider narrows the rest. */
const SHOWN = 50;

const priceOf = (g: ModelRow, kind: string) => g.rows.find((r) => r.kind === kind)?.price_per_million;

// Docs: Price table. The only thing that turns token counts into cost. The
// managed rows are read-only; your own rows and overrides win from their
// valid-from day, and a row for a contract wins for that contract's
// messages. Messages without counts and models without a price come first,
// never zero.
export function PriceTablePage(): ReactNode {
  const table = useQuery({ queryKey: ["price-table"], queryFn: api.priceTable });
  const messages = useQuery({ queryKey: ["messages", "all"], queryFn: () => api.messages() });
  const personName = usePersonName();
  const [adding, setAdding] = useState(false);
  const [find, setFind] = useState("");
  const [provider, setProvider] = useState("");
  const remove = useMutation({
    mutationFn: async (group: ModelRow) => {
      for (const row of group.rows) await api.reverse(row.id);
    },
    onSuccess: async () => {
      await refreshAll();
      notify("Row reversed");
    },
  });
  const missing = messages.data?.messages.filter((m) => m.cost_label !== "priced") ?? [];
  const allGroups = byModel(table.data?.rows ?? []);
  // The built-in table holds thousands of models: your own rows and the
  // models your messages use come first, then the rest, up to SHOWN rows.
  const used = new Set((messages.data?.messages ?? []).map((m) => m.model));
  const words = find.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const rank = (g: ModelRow) => (g.source !== "managed" ? 0 : used.has(g.model) ? 1 : 2);
  const matching = allGroups
    .filter((g) => (!provider || g.provider === provider) && words.every((w) => `${g.provider}/${g.model}`.toLowerCase().includes(w)))
    .toSorted((a, b) => rank(a) - rank(b));
  const groups = matching.slice(0, SHOWN);
  const allModels = new Set(allGroups.map((g) => `${g.provider}/${g.model}`)).size;
  const tableProviders = [...new Set(allGroups.map((g) => g.provider))].sort();
  const present = new Set((table.data?.rows ?? []).map((r) => r.kind));
  const columnKinds = [...kinds.filter((k, i) => i < 4 || present.has(k)), ...[...present].filter((k) => !kinds.includes(k))];
  return (
    <>
      <PageHeader title="Price table" lead="Per million tokens, US dollars." actions={<Button variant="primary" onClick={() => setAdding(true)}>Add a row</Button>} />
      <AddRowDialog open={adding} onOpenChange={setAdding} />
      {missing.length ? (
        <Section title={`${String(missing.length)} messages without a cost`} flush hint="Count errors and models not priced yet have no cost, never zero. A bill's check shows them until the counts or the row arrive.">
          <DataTable
            caption="Messages without a cost"
            stack
            rows={missing}
            rowKey={(m) => m.message_id}
            columns={[
              { key: "at", header: "When", cell: (m) => formatDateTime(m.at) },
              { key: "person", header: "Person", wide: true, cell: (m) => personName(m.person) },
              { key: "model", header: "Model", cell: (m) => <span className="font-mono text-caption">{m.provider ? `${m.provider}/${m.model}` : m.model}</span> },
              {
                key: "tokens",
                header: "Tokens",
                align: "right",
                cell: (m) => {
                  const counts = m.tokens as Record<string, number> | null | undefined;
                  return counts ? <span className="num">{formatTokens(Object.values(counts).reduce((a, b) => a + b, 0))}</span> : "none";
                },
              },
              { key: "why", header: "", cell: (m) => <Badge tone="exception">{m.cost_label === "count_error" ? "count error" : "not priced yet"}</Badge> },
            ]}
          />
        </Section>
      ) : messages.data ? (
        <Section title="Messages without a cost">
          <Empty title="Every message has a cost." />
        </Section>
      ) : null}
      <ClaudeCodePrices />
      <Section
        title="Rows in force"
        flush
        hint="The built-in rows come from LiteLLM's price list, with our own rows on top. Your rows win over them."
        actions={
          <>
            <Select aria-label="Provider" value={provider} onChange={(e) => setProvider(e.target.value)} className="w-44">
              <option value="">Every provider</option>
              {tableProviders.map((p) => (
                <option key={p} value={p}>{p}</option>
              ))}
            </Select>
            <Input type="search" aria-label="Search the price table" placeholder={`Find among ${allModels.toLocaleString("en-US")} models`} value={find} onChange={(e) => setFind(e.target.value)} className="w-64 max-sm:w-full" />
          </>
        }
      >
        {table.error ? <ErrorBox error={table.error} /> : null}
        {!table.data ? (
          <Loading />
        ) : (
          <DataTable
            caption="Price table"
            stack
            csvName="price-table.csv"
            rows={groups}
            empty="No model matches. Add a row for it."
            rowKey={(g) => g.id}
            columns={[
              {
                key: "model",
                header: "Model",
                cell: (g) => (
                  <span className="flex flex-wrap items-center gap-1.5">
                    <span className="font-mono text-small">{g.provider}/{g.model}</span>
                    {g.contract ? <Badge tone="accent">{g.contract}</Badge> : null}
                    {g.attribute ? <Badge tone="accent">{g.attribute}</Badge> : null}
                    {g.source === "organization" ? <Badge tone="accent">your row</Badge> : g.source === "imported" ? <Badge>imported</Badge> : null}
                  </span>
                ),
                csv: (g) => `${g.provider}/${g.model}`,
              },
              ...columnKinds.map((kind) => ({
                key: kind,
                header: kindName(kind),
                align: "right" as const,
                cell: (g: ModelRow) => <span className="num">{priceOf(g, kind) ?? <span className="text-muted">·</span>}</span>,
                csv: (g: ModelRow) => priceOf(g, kind) ?? null,
              })),
              { key: "from", header: "Valid from", wide: true, cell: (g) => g.valid_from, csv: (g) => g.valid_from },
              { key: "contract", header: "Contract", csvOnly: true, cell: (g) => g.contract, csv: (g) => g.contract },
              { key: "attribute", header: "Attribute", csvOnly: true, cell: (g) => g.attribute, csv: (g) => g.attribute },
              { key: "source", header: "Source", csvOnly: true, cell: (g) => g.source, csv: (g) => g.source },
              {
                key: "act",
                header: "",
                align: "right",
                cell: (g) =>
                  g.source === "organization" ? (
                    <Button size="sm" variant="danger" onClick={() => remove.mutate(g)}>
                      Reverse
                    </Button>
                  ) : null,
              },
            ]}
          />
        )}
        {matching.length > groups.length ? (
          <p className="border-t border-line px-5 py-3 text-small text-muted">
            {groups.length} of {matching.length.toLocaleString("en-US")} shown. Search or pick a provider to find a model.
          </p>
        ) : null}
        <FormError error={remove.error} />
      </Section>
    </>
  );
}

function AddRowDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const contracts = useQuery({ queryKey: ["contracts"], queryFn: api.contracts });
  const [provider, setProvider] = useState("anthropic");
  const [model, setModel] = useState("");
  const [kind, setKind] = useState("input");
  const [price, setPrice] = useState("");
  const [from, setFrom] = useState(today());
  const [contract, setContract] = useState("");
  const own = (contracts.data ?? []).filter((c) => c.provider === provider.trim());
  const add = useMutation({
    mutationFn: () => api.addPriceRow({ provider, model, kind: kind.trim(), price_per_million: price, valid_from: from, ...(contract && own.some((c) => c.key === contract) ? { contract } : {}) }),
    onSuccess: async () => {
      await refreshAll();
      notify("Row added", `${model} ${kind}`);
      setPrice("");
      onOpenChange(false);
    },
  });
  return (
    <Dialog open={open} onOpenChange={onOpenChange} title="Add a row" description="The same provider, model, kind and day overrides the managed row." wide>
      <form
        className="grid gap-3 sm:grid-cols-2"
        onSubmit={(e) => {
          e.preventDefault();
          add.mutate();
        }}
      >
        <Field label="Provider">
          <Input value={provider} onChange={(e) => setProvider(e.target.value)} />
        </Field>
        <Field label="Model">
          <Input value={model} onChange={(e) => setModel(e.target.value)} />
        </Field>
        <Field label="Token kind">
          <Input list="price-kinds" value={kind} onChange={(e) => setKind(e.target.value)} />
          <datalist id="price-kinds">{kinds.map((k) => <option key={k} value={k} />)}</datalist>
        </Field>
        <Field label="Price per million">
          <Input inputMode="decimal" value={price} onChange={(e) => setPrice(e.target.value)} />
        </Field>
        <Field label="Valid from">
          <Input type="date" value={from} onChange={(e) => setFrom(e.target.value)} />
        </Field>
        <Field label="Contract" hint="Empty: every contract">
          <Select value={contract} onChange={(e) => setContract(e.target.value)}>
            <option value="">Every contract</option>
            {own.map((c) => (
              <option key={c.key} value={c.key}>{c.title ? `${c.title} (${c.key})` : c.key}</option>
            ))}
          </Select>
        </Field>
        <div className="sm:col-span-2">
          <FormError error={add.error} />
        </div>
        <div className="flex justify-end gap-2 sm:col-span-2">
          <Button onClick={() => onOpenChange(false)}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={!model || !price || !kind.trim() || add.isPending}>
            Add the row
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
