import { useMutation, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import type { Bill, BillApi, Contract, ContractKind, Reconciliation } from "@/api/contract";
import { api } from "@/api/endpoints";
import { Amount, SpendCost } from "@/components/controls";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Empty, ErrorBox, Figure, Hint, Loading, Note, PageHeader, Section } from "@/components/ui/display";
import { Field, FormError, Input, Select, Textarea } from "@/components/ui/form";
import { DataTable } from "@/components/ui/table";
import { notify } from "@/components/ui/toast";
import { formatDate, formatDateTime, formatRange, lastMonth, counted } from "@/lib/format";
import { parseAmount, sum, toDecimal } from "@/lib/money";
import { refreshAll, useAttributes, useMe, useTags } from "@/lib/queries";
import { Segmented } from "@/components/ui/tabs";
import { today } from "@/lib/today";
import { currencies } from "./sign-in";
import { UploadCsvDialog } from "./bills-upload";
import { SignInContract } from "./bills-sign-in";
import { patternOf } from "./rules";

const providerName: Record<BillApi, string> = {
  anthropic_enterprise: "Anthropic Enterprise",
  anthropic_console: "Anthropic Console",
  openai: "OpenAI",
};

/** Where each provider's key comes from (docs: Bills, connect a provider). */
const keyHint: Record<BillApi, string> = {
  anthropic_enterprise: "An Enterprise Analytics API key with the read:analytics scope. The primary owner makes it in claude.ai under Organization settings, API.",
  anthropic_console: "An Admin API key, which starts with sk-ant-admin. A Console admin makes it in the Claude Console under Settings, Admin keys; ask yours. Without one, upload the export of the Console's Cost page under Upload CSV.",
  openai: "An Admin key, which starts with sk-admin-. An organization owner makes it in OpenAI under Organization settings, Admin keys.",
};

// Docs: Bills and reconciliation. Each bill is checked under its contract on
// its own range. Metered: bill = cost of its messages + what no message
// explains, zero or more. Flat: bill = fee + extra usage, and the plan
// covered the cost of its messages less the extra usage. Beside each check
// stands what it could hide: the provider's messages with no contract, and
// the part placed here by default (the fallback: the provider has only this
// contract), in plain words (onboarding round 9).
export function BillsPage(): ReactNode {
  const reconciliation = useQuery({ queryKey: ["reconciliation"], queryFn: api.reconciliation });
  const contracts = useQuery({ queryKey: ["contracts"], queryFn: api.contracts });
  const bills = useQuery({ queryKey: ["bills"], queryFn: api.bills });
  const rows = reconciliation.data?.toSorted((a, b) => b.to.localeCompare(a.to) || a.contract.localeCompare(b.contract)) ?? [];
  // A bill in force with no check yet: its currency has no exchange rate to
  // US dollars for its last day. It stands among the checks all the same.
  const waiting = (bills.data ?? []).filter((b) => !b.reversed_by && !b.reconciliation && !rows.some((r) => r.bill_id === b.id));
  const wrong = rows.filter((r) => r.a_message_is_wrong).length;
  const [uploading, setUploading] = useState(false);
  const [adding, setAdding] = useState(false);
  const titleOf = (key: string) => contracts.data?.find((c) => c.key === key)?.title ?? key;
  return (
    <>
      <PageHeader
        title="Bills"
        actions={
          <>
            <Button onClick={() => setUploading(true)}>Upload CSV</Button>
            <Button variant="primary" onClick={() => setAdding(true)}>Add a bill</Button>
          </>
        }
      />
      <UploadCsvDialog open={uploading} onOpenChange={setUploading} />
      <AddBillDialog open={adding} onOpenChange={setAdding} contracts={contracts.data ?? []} />
      {wrong ? <Note tone="exception">{wrong === 1 ? "1 bill: a message is wrong." : `${String(wrong)} bills: a message is wrong.`}</Note> : null}
      {reconciliation.error ? <ErrorBox error={reconciliation.error} /> : null}
      {!reconciliation.data ? (
        <Loading />
      ) : rows.length || waiting.length ? (
        <>
          {waiting.map((b) => <Waiting key={b.id} bill={b} title={titleOf(b.contract)} />)}
          {rows.map((r) => <Check key={r.bill_id} row={r} bill={bills.data?.find((b) => b.id === r.bill_id)} title={titleOf(r.contract)} allUsage={contracts.data?.find((c) => c.key === r.contract)?.fee_follows_all_usage ?? false} />)}
        </>
      ) : (
        <Section title="Checks">
          <Empty title="No bills yet." action={<Button size="sm" onClick={() => setAdding(true)}>Add a bill</Button>} />
        </Section>
      )}
      <Contracts contracts={contracts.data} bills={bills.data ?? []} checks={rows} error={contracts.error} />
      <Connections />
    </>
  );
}

/**
 * A flat contract's fee: the one on the contract, else the fee of its latest
 * bill, in that bill's currency.
 */
function feeOf(c: Contract, bills: Bill[]): ReactNode {
  if (c.kind !== "flat") return null;
  if (c.fee) return <Amount value={c.fee} />;
  const latest = bills.filter((b) => b.contract === c.key && !b.reversed_by && b.fee).toSorted((a, b) => b.to.localeCompare(a.to))[0];
  return latest ? <Amount value={latest.fee} currency={latest.currency} /> : <span className="text-muted">not known</span>;
}

/** How a seat plan's fee is divided over clients: by its own messages, by all usage, or by fixed shares. */
function feeSplitText(c: Contract, latest: Reconciliation | undefined, titleOf: (by: string, key: string) => string): ReactNode {
  if (c.kind !== "flat") return null;
  const shares = c.fee_shares;
  const thin = latest?.thin_base ? <> <Badge tone="exception">thin base</Badge></> : null;
  if (c.fee_follows_all_usage && !shares) return <span className="text-muted">by all usage{thin}</span>;
  if (!shares) return <span className="text-muted">by its own messages{thin}</span>;
  // By the values' titles, such as Acme GmbH, as the Change dialog and reports show them.
  const parts = Object.entries(shares.percents).map(([key, percent]) => `${titleOf(shares.by, key)} ${String(percent)} %`);
  if (shares.unassigned) parts.push(`No ${shares.by} (internal) ${String(shares.unassigned)} %`);
  return parts.join(", ");
}

/** The latest check of a contract, the one its fee split was last measured on. */
function latestCheck(checks: Reconciliation[], key: string): Reconciliation | undefined {
  return checks.filter((r) => r.contract === key).toSorted((a, b) => b.to.localeCompare(a.to))[0];
}

/**
 * The warning beside a fee that rests on a thin base: the usage it is spread
 * over cost under 5 % of the fee (ADR 0040), so a few small runs decide
 * where the whole fee goes.
 */
export function ThinBase({ fee, base, currency, all, here = false }: { fee: string | null | undefined; base: string | null | undefined; currency: string; all: boolean; here?: boolean }) {
  return (
    <Note tone="exception">
      The fee of <Amount value={fee ?? null} currency={currency} /> is spread over reports' rows, such as clients or teams, by only <Amount value={base ?? null} currency={currency} /> of {all ? "usage" : "this plan's own messages"}, under 5 % of the fee. A few small runs decide where all of it goes. {all ? "All usage still suits a chat-only plan; for a steadier split, such as by headcount, choose " : "If most seats are used for chat, choose All usage or "}Fixed shares{here ? " above" : " under Contracts, Change"}.
    </Note>
  );
}

/** Every contract of the organization: from its bills, its values of `contract` and its rules. */
function Contracts({ contracts, bills, checks, error }: { contracts: Contract[] | undefined; bills: Bill[]; checks: Reconciliation[]; error: Error | null }) {
  const [editing, setEditing] = useState<Contract | null>(null);
  const tags = useTags();
  const attributes = useAttributes();
  const titleOf = (by: string, key: string) => [...(tags.data ?? []), ...(attributes.data ?? [])].find((n) => n.name === by)?.values.find((v) => v.key === key)?.title ?? key;
  return (
    <Section title="Contracts" flush hint="Each bill and each message is under one contract. A new contract comes with a bill, a value of contract under Tags, or a rule.">
      {error ? <div className="px-5 pb-5"><ErrorBox error={error} /></div> : null}
      {!contracts ? (
        error ? null : <div className="px-5 pb-5"><Loading /></div>
      ) : (
        <DataTable
          caption="Contracts"
          stack
          rows={contracts}
          rowKey={(c) => c.key}
          empty="No contracts yet. The first bill brings one."
          columns={[
            { key: "key", header: "Contract", cell: (c) => <span className="inline-flex flex-col items-end sm:items-start"><span className="font-medium">{c.title ?? c.key}</span>{c.title ? <span className="font-mono text-caption text-muted">{c.key}</span> : null}{c.signed_in ? <SignInContract contract={c} contracts={contracts} /> : null}</span> },
            { key: "provider", header: "Provider", cell: (c) => c.provider },
            { key: "kind", header: "Kind", cell: (c) => <KindBadge kind={c.kind} fee={false} /> },
            { key: "fee", header: "Fee per month", align: "right", cell: (c) => feeOf(c, bills) },
            { key: "split", header: "Fee split", cell: (c) => feeSplitText(c, latestCheck(checks, c.key), titleOf) },
            { key: "edit", header: "", align: "right", cell: (c) => (c.kind === "flat" ? <Button size="sm" variant="ghost" onClick={() => setEditing(c)}>Change</Button> : null) },
          ]}
        />
      )}
      {editing ? <FeeSplitDialog key={editing.key} contract={editing} latest={latestCheck(checks, editing.key)} onClose={() => setEditing(null)} /> : null}
    </Section>
  );
}

// Docs: Bills, "Seat plans and clients". A seat plan's fee goes to each
// client by its share of the cost of the plan's own messages that month,
// unless the contract sets fixed shares that add up to 100, or follows all
// usage (a chat-only plan's choice).
function FeeSplitDialog({ contract: c, latest, onClose }: { contract: Contract; latest: Reconciliation | undefined; onClose: () => void }) {
  const tags = useTags();
  // Shares go by a tag, such as client, or by an attribute, such as team.
  const attributes = useAttributes();
  const names = [...(tags.data ?? []).filter((n) => n.name !== "contract"), ...(attributes.data ?? [])];
  const saved = c.fee_shares ? "fixed" : c.fee_follows_all_usage ? "all" : "use";
  const [mode, setMode] = useState<"use" | "all" | "fixed">(saved);
  const [by, setBy] = useState(c.fee_shares?.by ?? "client");
  const [percents, setPercents] = useState<Record<string, string>>(Object.fromEntries(Object.entries(c.fee_shares?.percents ?? {}).map(([k, p]) => [k, String(p)])));
  // The share kept on no value of `by`, such as internal work on no client.
  const [unassigned, setUnassigned] = useState(c.fee_shares?.unassigned ? String(c.fee_shares.unassigned) : "");
  const values = names.find((n) => n.name === by)?.values ?? [];
  const chosen = Object.entries(percents).filter(([key, p]) => p.trim() !== "" && Number(p) !== 0 && values.some((v) => v.key === key));
  const total = chosen.reduce((sum, [, p]) => sum + Number(p), Number(unassigned || "0"));
  // Shares are whole percents (the contract keeps them as such): say so
  // rather than drop a typed decimal point and turn 15.5 into 155.
  const notWhole = [...chosen.map(([, p]) => p), unassigned].filter((p) => p.trim() !== "" && !/^\d{1,3}$/.test(p.trim()));
  const save = useMutation({
    mutationFn: () =>
      api.addTagValue("contract", {
        key: c.key,
        ...(c.title ? { title: c.title } : {}),
        contract: {
          provider: c.provider,
          kind: c.kind,
          ...(c.fee ? { fee: c.fee } : {}),
          ...(mode === "fixed" ? { fee_shares: { by, percents: Object.fromEntries(chosen.map(([key, p]) => [key, Number(p)])), unassigned: Number(unassigned || "0") } } : {}),
          ...(mode === "all" ? { fee_follows_all_usage: true } : {}),
        },
      }),
    onSuccess: async () => {
      await refreshAll();
      notify("Fee split saved", c.title ?? c.key);
      onClose();
    },
  });
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title={`Fee of ${c.title ?? c.key}`} description="How each month's fee goes to clients or teams in reports.">
      <form className="flex flex-col gap-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
        <Segmented label="Divide the fee" value={mode} onValueChange={setMode} options={[{ value: "use", label: "Its own messages" }, { value: "all", label: "All usage" }, { value: "fixed", label: "Fixed shares" }]} />
        {mode === "fixed" ? (
          <>
            <Field label="Shares of">
              <Select value={by} onChange={(e) => { setBy(e.target.value); setPercents({}); setUnassigned(""); }}>
                {names.map((n) => <option key={n.name} value={n.name}>{n.name}</option>)}
              </Select>
            </Field>
            {values.length ? (
              <div className="flex flex-col gap-2">
                {values.map((v) => (
                  <label key={v.key} className="grid grid-cols-[1fr_6rem] items-center gap-3 text-body">
                    <span>{v.title ?? v.key}</span>
                    <Input aria-label={`Percent for ${v.key}`} inputMode="numeric" value={percents[v.key] ?? ""} placeholder="0" onChange={(e) => setPercents({ ...percents, [v.key]: e.target.value })} />
                  </label>
                ))}
                <label className="grid grid-cols-[1fr_6rem] items-center gap-3 border-t border-line pt-2 text-body">
                  <span>No {by} (internal) <span className="block text-caption text-muted">Kept on no {by}, such as your own work</span></span>
                  <Input aria-label={`Percent for no ${by}`} inputMode="numeric" value={unassigned} placeholder="0" onChange={(e) => setUnassigned(e.target.value)} />
                </label>
                {notWhole.length ? (
                  <p role="alert" className="text-small text-exception">{`Shares are whole percents: ${notWhole.join(", ")} ${notWhole.length === 1 ? "is not one. Round it" : "are not. Round them"}, such as 15 or 16, so the total is still 100.`}</p>
                ) : (
                  <div className={`flex justify-between text-small ${total === 100 ? "text-muted" : "text-exception"}`}>
                    <span>Total</span>
                    <span className="num">{total} %</span>
                  </div>
                )}
              </div>
            ) : (
              <Empty title={`No values of ${by} yet.`} />
            )}
          </>
        ) : null}
        {mode === saved && mode !== "fixed" && latest?.thin_base ? <ThinBase fee={latest.fee} base={latest.fee_base} currency={latest.currency} all={mode === "all"} here /> : null}
        {mode === "fixed" ? null : mode === "all" ? (
          <p className="text-small text-muted">For a chat-only plan, whose seats send no messages the service sees. Each month, each row of a report, such as a client or a team, gets the part of the fee that matches its part of the cost of all messages, under any contract.</p>
        ) : (
          <p className="text-small text-muted">Each month, each row of a report, such as a client or a team, gets the part of the fee that matches its part of the cost of this plan's own messages. A month with none leaves the fee unassigned, on no row.</p>
        )}
        <FormError error={save.error} />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={save.isPending || (mode === "fixed" && (total !== 100 || notWhole.length > 0))}>Save</Button>
        </div>
      </form>
    </Dialog>
  );
}

/** Where a check stands, in one badge. */
function status(r: Reconciliation): ReactNode {
  if (r.a_message_is_wrong) return <Badge tone="exception">a message is wrong</Badge>;
  // Nothing is covered and nothing is balanced before any message arrives.
  if (r.message_count === 0) return <Badge>no usage yet</Badge>;
  // Messages whose model has no price yet are usage all the same: say how many, not "no usage".
  if (r.not_priced_messages === r.message_count) return <span title={`No price row for ${r.not_priced_models.join(", ")}: add one under Price table, or the fee cannot follow these messages.`}><Badge tone="exception">{counted(r.message_count, "message")}, not priced yet</Badge></span>;
  if (r.contract_kind === "flat" && (r.covered === null || r.covered === undefined)) return <Badge>fee not known</Badge>;
  // Part of a bill that no message explains is normal on an API account,
  // such as its chat app or a script: a badge only when there is something
  // to do, messages of the provider with no contract (onboarding round 7).
  if (Number(r.unexplained) > 0) return Number(r.same_provider_no_contract) > 0 ? <Badge tone="exception">messages with no contract</Badge> : null;
  if (r.covered !== null && r.covered !== undefined) return Number(r.covered) > 0 ? <Badge tone="posted">covered</Badge> : <Badge>nothing covered</Badge>;
  return <Badge tone="posted">balanced</Badge>;
}

/** The contract's kind, the same word on the card, the table and the API; a metered bill with a fixed fee says so. */
function KindBadge({ kind, fee }: { kind: string; fee: boolean }) {
  const flat = kind === "flat";
  return <Badge tone={flat ? "accent" : "neutral"}>{flat ? "flat" : fee ? "metered + fixed fee" : "metered"}</Badge>;
}

/** Short help for the words of a check, behind a Hint, so the card reads without the docs. */
const termHelp = {
  covered: "What this plan's messages would have cost at the price table, less the extra usage: what the fee bought you.",
  unexplained: "The part of the bill no message accounts for, such as use of the provider's own chat app or a job that sends no usage. Below zero, a message is wrong.",
  extra: "What the provider billed on top of the fee.",
  noContract: "Messages of this provider in these days that have no contract yet, such as a script that reports only its provider. On a pay-as-you-go bill, put them on its contract below; otherwise give them one with a rule. Until then this check leaves them out.",
  fallback: "Messages that came to this contract only because it is your one contract with their provider: nothing else said where they belong. Claude Code with an API key comes here beside a seat plan, which never pays for API-key usage. If you have a second account with this provider, add a rule.",
};

/** A word of a check with its short help beside it. */
function Term({ text, help }: { text: string; help: string }) {
  return (
    <span className="inline-flex items-center gap-1">
      {text}
      <Hint label={`About ${text}`}>{help}</Hint>
    </span>
  );
}

/** One bill's check under its contract: three to five figures, then what stands beside it. */
function Check({ row: r, bill, title, allUsage }: { row: Reconciliation; bill: Bill | undefined; title: string; allUsage: boolean }) {
  const flat = r.contract_kind === "flat";
  // A metered bill with a fixed fee, such as a cloud's provisioned throughput.
  const provisioned = !flat && r.fee !== null && r.fee !== undefined;
  const money = (value: string | null | undefined) => <Amount value={value ?? null} currency={r.currency} />;
  // The bill as invoiced, when the provider charged in another currency than the check shows.
  const invoiced = r.invoiced_currency !== r.currency ? <Amount value={r.invoiced} currency={r.invoiced_currency} /> : null;
  // The check falls back to US dollars while the rate to the reporting currency is missing.
  const { organization } = useMe();
  const noRate = r.currency !== organization.reporting_currency;
  return (
    <div role="group" aria-label={`${title} ${formatRange(r.from, r.to)}`}>
      <Section
        title={title}
        actions={
          <span className="flex flex-wrap items-center gap-2 text-small text-muted">
            {formatRange(r.from, r.to)}
            <KindBadge kind={r.contract_kind} fee={provisioned} />
            {r.final ? null : <Badge>not final</Badge>}
            {status(r)}
          </span>
        }
      >
        <div className={`grid grid-cols-2 gap-4 ${provisioned ? "sm:grid-cols-5" : flat ? "sm:grid-cols-4" : "sm:grid-cols-3"}`}>
          <div className="min-w-0">
            <Figure size="lg" label="Bill" value={money(r.bill)} />
            {invoiced ? <div className="mt-0.5 text-caption text-muted">Invoiced {invoiced}</div> : null}
          </div>
          {flat || provisioned ? (
            <>
              <Figure label={provisioned ? "Fixed fee" : "Fee"} value={money(r.fee)} />
              <Figure label={<Term text={provisioned ? "On-demand usage" : "Extra usage"} help={termHelp.extra} />} value={money(r.extra_usage)} />
              <Figure label={<Term text="Covered" help={termHelp.covered} />} tone={r.a_message_is_wrong ? "exception" : undefined} value={money(r.covered)} />
              {provisioned ? <Figure label={<Term text="No message explains" help={termHelp.unexplained} />} tone={r.a_message_is_wrong ? "exception" : undefined} value={money(r.unexplained)} /> : null}
            </>
          ) : (
            <>
              <Figure label="Cost of messages" value={money(r.messages)} />
              <Figure label={<Term text="No message explains" help={termHelp.unexplained} />} tone={r.a_message_is_wrong ? "exception" : undefined} value={money(r.unexplained)} />
            </>
          )}
        </div>
        {provisioned && bill ? <FeeModels bill={bill} row={r} title={title} /> : null}
        {r.priced_models_no_contract.length ? (
          <div className="mt-4 flex flex-col gap-2 border-t border-line pt-3 text-small">
            {r.priced_models_no_contract.map((found) => <ModelWithoutContract key={found.model} found={found} contract={r.contract} title={title} currency={r.currency} onDemand />)}
          </div>
        ) : null}
        {r.thin_base && provisioned ? (
          <div className="mt-4 [&>*]:mb-0">
            <Note tone="exception">
              <b>Thin base.</b> The fixed fee of {money(r.fee)} goes to people and clients by only {money(r.fee_base)} of the provisioned models' messages, under 5 % of the fee. A few small runs decide who carries all of it. Check that the names above are all the provisioned models and deployments.
            </Note>
          </div>
        ) : r.thin_base ? (
          <div className="mt-4 [&>*]:mb-0"><ThinBase fee={r.fee} base={r.fee_base} currency={r.currency} all={allUsage} /></div>
        ) : null}
        {noRate ? (
          <p className="mt-4 border-t border-line pt-3 text-small text-exception">
            Shown in {r.currency}: no {r.currency} to {organization.reporting_currency} rate for {formatDate(r.to)} or an earlier day is known yet. The exchange rate refresh brings it, and the check then shows in {organization.reporting_currency}.
          </p>
        ) : null}
        {/* The two lines beside the check whenever they hold money, so a check cannot balance by leaving messages out; at 0.00 they say nothing (ADR 0047). */}
        {flat || provisioned || Number(r.same_provider_no_contract) !== 0 || Number(r.contract_from_fallback) !== 0 || r.count_errors || r.not_priced_models.length ? (
        <ul className="mt-4 flex flex-col gap-1 border-t border-line pt-3 text-small">
          {flat || provisioned ? (
            <li className="flex justify-between gap-3 text-muted">
              <span>Cost of messages</span>
              {money(r.messages)}
            </li>
          ) : null}
          {Number(r.same_provider_no_contract) === 0 ? null : (
            <li className="flex justify-between gap-3 text-exception">
              <Term text="Same provider, no contract" help={termHelp.noContract} />
              {money(r.same_provider_no_contract)}
            </li>
          )}
          {/* A seat plan never pays for API-key usage (ADR 0045), so only a metered bill offers to take these. */}
          {!flat && Number(r.same_provider_no_contract) > 0 ? <TakeNoContract billId={r.bill_id} title={title} /> : null}
          {Number(r.contract_from_fallback) === 0 ? null : (
            <li className="flex justify-between gap-3 text-muted">
              <Term text="Placed here by default" help={termHelp.fallback} />
              {money(r.contract_from_fallback)}
            </li>
          )}
          {r.count_errors ? (
            <li className="flex justify-between gap-3 text-exception">
              <span>Count errors</span>
              <span className="num">{counted(r.count_errors, "message")}</span>
            </li>
          ) : null}
          {/* The check names the models only; their messages and tokens are on the price table. */}
          {r.not_priced_models.length ? (
            <li className="flex justify-between gap-3 text-exception">
              <span>Not priced yet</span>
              <span className="font-mono text-caption">{r.not_priced_models.join(", ")}</span>
            </li>
          ) : null}
        </ul>
        ) : null}
      </Section>
    </div>
  );
}

/**
 * One click for the line above (ADR 0045): the bill's contract, by hand, on
 * every session with a message of its provider in its days and no contract.
 */
function TakeNoContract({ billId, title }: { billId: string; title: string }) {
  const take = useMutation({
    mutationFn: () => api.takeNoContract(billId),
    onSuccess: async (done) => {
      await refreshAll();
      notify(`On ${title}`, done.sessions === 1 ? "1 session" : `${String(done.sessions)} sessions`);
    },
  });
  return (
    <li className="flex flex-wrap items-center justify-end gap-2">
      <FormError error={take.error} />
      <Button size="sm" onClick={() => take.mutate()} disabled={take.isPending}>Put these on {title}</Button>
    </li>
  );
}

/**
 * Which messages a metered bill's fixed fee goes to in reports (ADR 0043):
 * those of the provisioned models or deployments the bill names, else no one.
 */
function FeeModels({ bill, row, title }: { bill: Bill; row: Reconciliation; title: string }) {
  const [open, setOpen] = useState(false);
  const named = bill.fee_models;
  return (
    <div className="mt-4 flex flex-col gap-2 border-t border-line pt-3 text-small">
      <div className="flex flex-wrap items-center justify-between gap-2">
        {named.length ? (
          <span>
            Fixed fee goes to the messages of <span className="font-mono text-caption">{named.join(", ")}</span>
          </span>
        ) : (
          <span className="text-exception">Fixed fee goes to no one in reports until you name the provisioned models or deployments.</span>
        )}
        <Button size="sm" onClick={() => setOpen(true)}>{named.length ? "Change" : "Name models"}</Button>
      </div>
      {row.fee_models_no_contract.map((found) => <ModelWithoutContract key={found.model} found={found} contract={row.contract} title={title} currency={row.currency} />)}
      {open ? <FeeModelsDialog bill={bill} onClose={() => setOpen(false)} /> : null}
    </div>
  );
}

/**
 * Messages of a model that have no contract: a provisioned model the bill
 * names, so the fixed fee cannot reach them, or (`onDemand`) a model the
 * price table prices under this bill's provider alone, such as an on-demand
 * Azure deployment. Their agent names no provider, as Codex does on Azure.
 * The provider is never guessed (ADR 0028); the card offers the rule that
 * puts the model on the bill's contract, and the org manager adds it.
 */
function ModelWithoutContract({ found, contract, title, currency, onDemand = false }: { found: Reconciliation["fee_models_no_contract"][number]; contract: string; title: string; currency: string; onDemand?: boolean }) {
  const [open, setOpen] = useState(false);
  const them = found.messages === 1 ? "it" : "them";
  return (
    <div className="flex flex-wrap items-center justify-between gap-2 text-exception">
      <span>
        {counted(found.messages, "message")} of <span className="font-mono text-caption">{found.model}</span> (<SpendCost cost={found.cost} messages={found.messages} notPriced={found.not_priced} currency={currency} inline />) {found.messages === 1 ? "has" : "have"} no contract, so {onDemand ? `this check and reports by contract leave ${them} out. The price table prices ${found.model} under this bill's provider alone, but the agent named no provider` : `the fixed fee and this check leave ${them} out. That happens when the agent names no provider`}, such as Codex on Azure.
      </span>
      <Button size="sm" onClick={() => setOpen(true)}>Put {them} on {title}</Button>
      {open ? <ModelRuleDialog model={found.model} contract={contract} title={title} onClose={() => setOpen(false)} /> : null}
    </div>
  );
}

/** The rule the card suggests, filled in: the model, as the messages name it, gives the bill's contract. */
function ModelRuleDialog({ model, contract, title, onClose }: { model: string; contract: string; title: string; onClose: () => void }) {
  const [name, setName] = useState(`${model} on ${title}`);
  const add = useMutation({
    mutationFn: () => api.addRule({ name: name.trim(), signal: "model", pattern: patternOf("is", model), tag_name: "contract", key: contract }),
    onSuccess: async () => {
      await refreshAll();
      notify("Rule added", `Messages of ${model} are on ${title}.`);
      onClose();
    },
  });
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title="Add a contract rule" description={`Every message of ${model}, earlier ones too, gets this bill's contract. The rule stays under Rules, where you can remove it.`}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          add.mutate();
        }}
      >
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-small">
          <dt className="text-muted">Signal</dt>
          <dd className="font-mono text-caption">model</dd>
          <dt className="text-muted">Is exactly</dt>
          <dd className="font-mono text-caption break-all">{model}</dd>
          <dt className="text-muted">Contract</dt>
          <dd className="font-mono text-caption">{contract}</dd>
        </dl>
        <Field label="Rule name">
          <Input value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <FormError error={add.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={!name.trim() || add.isPending}>Add the rule</Button>
        </div>
      </form>
    </Dialog>
  );
}

function FeeModelsDialog({ bill, onClose }: { bill: Bill; onClose: () => void }) {
  const [text, setText] = useState(bill.fee_models.join("\n"));
  const models = text.split(/[\n,]/).map((name) => name.trim()).filter((name) => name !== "");
  const save = useMutation({
    mutationFn: () => api.setFeeModels(bill.id, { models }),
    onSuccess: async () => {
      await refreshAll();
      notify("Saved", models.length ? "Reports spread the fixed fee over these models' messages." : "The fixed fee stays on no one.");
      onClose();
    },
  });
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }} title="Provisioned models" description="Which messages the fixed fee paid for.">
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          save.mutate();
        }}
      >
        <Field label="Models or deployments, one per line" hint="As your agents send them: a Bedrock provisioned model ARN, an Azure deployment name. Messages of other models carry none of the fee.">
          <Textarea rows={3} className="font-mono text-caption" value={text} onChange={(e) => setText(e.target.value)} />
        </Field>
        <FormError error={save.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={save.isPending}>Save</Button>
        </div>
      </form>
    </Dialog>
  );
}

/** A bill with no check yet, because its currency has no exchange rate to US dollars yet. */
function Waiting({ bill: b, title }: { bill: Bill; title: string }) {
  const flat = b.contract_kind === "flat";
  const money = (value: string | null | undefined) => <Amount value={value ?? null} currency={b.currency} />;
  return (
    <div role="group" aria-label={`${title} ${formatRange(b.from, b.to)}`}>
      <Section
        title={title}
        actions={
          <span className="flex flex-wrap items-center gap-2 text-small text-muted">
            {formatRange(b.from, b.to)}
            <KindBadge kind={b.contract_kind ?? "metered"} fee={!flat && b.fee !== null && b.fee !== undefined} />
            <Badge tone="exception">not checked yet</Badge>
          </span>
        }
      >
        <div className={`grid grid-cols-2 gap-4 ${flat ? "sm:grid-cols-3" : ""}`}>
          <Figure size="lg" label="Bill" value={money(b.amount)} />
          {flat ? (
            <>
              <Figure label="Fee" value={money(b.fee)} />
              <Figure label="Extra usage" value={money(b.extra_usage)} />
            </>
          ) : null}
        </div>
        <p className="mt-4 border-t border-line pt-3 text-small text-muted">
          The check runs in US dollars. It shows once the {b.currency} rate for {formatDate(b.to)} or an earlier day is known; the daily rate refresh brings it.
        </p>
      </Section>
    </div>
  );
}

function Connections() {
  const connections = useQuery({ queryKey: ["bill-connections"], queryFn: api.billConnections });
  const [connecting, setConnecting] = useState(false);
  const pull = useMutation({ mutationFn: api.pullBills, onSuccess: async () => { await refreshAll(); notify("Pull started"); } });
  const disconnect = useMutation({ mutationFn: api.disconnectBill, onSuccess: refreshAll });
  const list = connections.data ?? [];
  return (
    <Section
      title="Connected providers"
      flush={list.length > 0}
      hint="Pulled once a day for the last 62 days."
      actions={<Button size="sm" onClick={() => setConnecting(true)}>Connect</Button>}
    >
      <ConnectDialog open={connecting} onOpenChange={setConnecting} />
      {list.length ? (
        <DataTable
          caption="Connected providers"
          stack
          rows={list}
          rowKey={(c) => c.id}
          columns={[
            { key: "provider", header: "Provider", cell: (c) => <span className="font-medium">{providerName[c.provider]}</span> },
            { key: "key", header: "Key", wide: true, cell: (c) => <span className="font-mono text-caption">{c.key_hint}</span> },
            { key: "status", header: "Status", cell: (c) => <span className="flex flex-col"><Badge tone={c.status === "ok" ? "posted" : "exception"}>{c.status}</Badge>{c.message ? <span className="text-caption text-exception">{c.message}</span> : null}</span> },
            { key: "last", header: "Last pull", cell: (c) => (c.last_pull_at ? formatDateTime(c.last_pull_at) : "not yet") },
            {
              key: "act",
              header: "",
              align: "right",
              cell: (c) => (
                <span className="flex justify-end gap-2">
                  <Button size="sm" onClick={() => pull.mutate(c.id)}>Pull now</Button>
                  <Button size="sm" variant="danger" onClick={() => disconnect.mutate(c.id)}>Disconnect</Button>
                </span>
              ),
            },
          ]}
        />
      ) : (
        <Empty title="No provider connected." />
      )}
      <FormError error={pull.error ?? disconnect.error} />
    </Section>
  );
}

function ConnectDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const [provider, setProvider] = useState<BillApi>("anthropic_console");
  const [key, setKey] = useState("");
  const connect = useMutation({
    mutationFn: () => api.connectBill({ provider, key }),
    onSuccess: async () => {
      await refreshAll();
      setKey("");
      onOpenChange(false);
      notify("Connected", "Pulled once a day for the last 62 days.");
    },
  });
  return (
    <Dialog open={open} onOpenChange={onOpenChange} title="Connect a provider">
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          connect.mutate();
        }}
      >
        <Field label="Provider to connect">
          <Select value={provider} onChange={(e) => setProvider(e.target.value as BillApi)}>
            {(Object.keys(providerName) as BillApi[]).map((p) => (
              <option key={p} value={p}>{providerName[p]}</option>
            ))}
          </Select>
        </Field>
        <Field label="Admin key" hint={keyHint[provider]}>
          <Input type="password" value={key} onChange={(e) => setKey(e.target.value)} />
        </Field>
        <FormError error={connect.error} />
        <div className="flex justify-end gap-2">
          <Button onClick={() => onOpenChange(false)}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={!key || connect.isPending}>Connect</Button>
        </div>
      </form>
    </Dialog>
  );
}

/** A new contract named in the dialog. */
const NEW = "__new";
/** A provider typed in. */
const OTHER = "__other";

/** Providers as bills and messages spell them, with the names people know. */
const providers: { value: string; label: string }[] = [
  { value: "anthropic", label: "Anthropic (Claude)" },
  { value: "openai", label: "OpenAI (ChatGPT, Codex)" },
  { value: "google", label: "Google (Gemini)" },
  { value: "github", label: "GitHub (Copilot)" },
  { value: "cursor", label: "Cursor" },
  { value: "aws_bedrock", label: "Amazon Bedrock" },
  { value: "gcp_vertex", label: "Google Cloud's Agent Platform (Vertex AI)" },
  { value: "azure_foundry", label: "Microsoft Foundry" },
];

/** A name as a key: small letters, digits and `-`, such as `claude-team`. */
export function keyOf(name: string): string {
  return name.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
}

/** A provider as bills spell it: small letters, digits and `_`. */
function providerKey(name: string): string {
  return name.toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "");
}

/** The fee plus the extra usage, as the bill's amount; null while a figure is not a number. */
function flatAmount(fee: string, extra: string, currency: string): string | null {
  const parts = [fee, extra].filter((text) => text.trim() !== "").map((text) => parseAmount(text, currency));
  if (!parts.length || parts.some((part) => part === null)) return null;
  return toDecimal(sum(parts.filter((part) => part !== null), currency));
}

// Docs: Bills, by hand. A buyer's words first: a seat plan or pay as you go,
// a provider from a list, and a contract named in plain words; the key, the
// kind and the bill's amount follow from them.
function AddBillDialog({ open, onOpenChange, contracts }: { open: boolean; onOpenChange: (open: boolean) => void; contracts: Contract[] }) {
  // The organization comes with the signed-in account, so the reporting
  // currency is there before the dialog opens, never a USD placeholder.
  const { organization } = useMe();
  const month = lastMonth(today());
  const [kind, setKind] = useState<ContractKind>("flat");
  const [providerChoice, setProviderChoice] = useState("anthropic");
  const [otherProvider, setOtherProvider] = useState("");
  const [contract, setContract] = useState("");
  const [newName, setNewName] = useState("");
  const [from, setFrom] = useState(month.from);
  const [to, setTo] = useState(month.to);
  const [amount, setAmount] = useState("");
  const [currency, setCurrency] = useState("");
  const [fee, setFee] = useState("");
  const [extra, setExtra] = useState("");
  const provider = providerChoice === OTHER ? providerKey(otherProvider) : providerChoice;
  const shownCurrency = currency || organization.reporting_currency;
  const ofProvider = contracts.filter((c) => c.provider === provider && c.kind === kind);
  // The provider's only contract of this kind is the default; else a new one.
  // A Claude sign-in's own contract can be picked, but is never the default.
  const usual = ofProvider.filter((c) => !c.signed_in);
  const picked = contract === "" ? (usual.length === 1 ? (usual[0]?.key ?? NEW) : NEW) : contract;
  const chosen = ofProvider.find((c) => c.key === picked);
  const providerLabel = providers.find((p) => p.value === provider)?.label.replace(/ \(.*\)$/, "") ?? (otherProvider.trim() || "Provider");
  const suggested = `${providerLabel} ${kind === "flat" ? "seats" : "API"}`;
  const newKey = keyOf(newName || suggested);
  const billAmount = kind === "flat" ? flatAmount(fee, extra, shownCurrency) : amount.trim();
  // The name as typed, such as "Claude Team", is the new contract's title; the key is made from it.
  const newTitle = (newName.trim() || suggested).trim();
  const add = useMutation({
    mutationFn: async () => {
      const added = await api.addBill({
        provider,
        from,
        to,
        amount: billAmount ?? "",
        currency: shownCurrency,
        typed_in: true,
        ...(chosen ? { contract: chosen.key } : { contract: newKey, contract_kind: kind }),
        ...(kind === "flat" && fee.trim() ? { fee: fee.trim() } : {}),
        ...(kind === "flat" && extra.trim() ? { extra_usage: extra.trim() } : {}),
      });
      // The bill made the contract with its terms; the title keeps them.
      if (added.stored && !chosen && newTitle && newTitle !== newKey) await api.addTagValue("contract", { key: newKey, title: newTitle });
      return added;
    },
    onSuccess: async ({ stored }) => {
      await refreshAll();
      // The same bill a second time changes nothing; say so rather than "added" (onboarding round 8).
      notify(stored ? "Bill added" : "This bill was already there", `${chosen?.title ?? chosen?.key ?? newTitle}, ${formatRange(from, to)}${stored ? "" : ": same figures, nothing changed"}`);
      setAmount("");
      setFee("");
      setExtra("");
      setNewName("");
      onOpenChange(false);
    },
  });
  const pickKind = (next: ContractKind) => {
    setKind(next);
    setContract("");
  };
  return (
    <Dialog open={open} onOpenChange={onOpenChange} title="Add a bill" wide>
      <form
        className="grid gap-3 sm:grid-cols-2"
        onSubmit={(e) => {
          e.preventDefault();
          add.mutate();
        }}
      >
        <fieldset className="sm:col-span-2">
          <legend className="mb-1.5 text-small font-medium text-ink-soft">What kind of bill?</legend>
          <div className="grid gap-2 sm:grid-cols-2">
            {([
              { value: "flat", label: "Seat plan or subscription", word: "flat" },
              { value: "metered", label: "Pay as you go", word: "metered" },
            ] as const).map((option) => (
              <label key={option.value} className={`flex cursor-pointer items-center gap-2 rounded-md border px-3 py-2 text-body ${kind === option.value ? "border-accent bg-accent-tint" : "border-line-strong bg-surface hover:bg-hover"}`}>
                <input type="radio" name="bill-kind" value={option.value} checked={kind === option.value} onChange={() => pickKind(option.value)} className="accent-[var(--tc-ink)]" />
                {option.label} <span className="text-caption text-muted">({option.word})</span>
              </label>
            ))}
          </div>
        </fieldset>
        <Field label="Provider">
          <Select
            value={providerChoice}
            onChange={(e) => {
              setProviderChoice(e.target.value);
              setContract("");
            }}
          >
            {providers.map((p) => (
              <option key={p.value} value={p.value}>{p.label}</option>
            ))}
            {[...new Set(contracts.map((c) => c.provider))].filter((p) => !providers.some((known) => known.value === p)).map((p) => (
              <option key={p} value={p}>{p}</option>
            ))}
            <option value={OTHER}>Another provider</option>
          </Select>
        </Field>
        {providerChoice === OTHER ? (
          <Field label="Provider name" hint={provider ? `Saved as ${provider}` : "Such as Mistral"}>
            <Input value={otherProvider} onChange={(e) => setOtherProvider(e.target.value)} />
          </Field>
        ) : null}
        <Field label="Contract" className="sm:col-span-2" hint="What the provider charges you under, such as your API account or your seat plan.">
          <Select value={picked} onChange={(e) => setContract(e.target.value)}>
            {ofProvider.map((c) => (
              <option key={c.key} value={c.key}>{c.title ?? c.key}</option>
            ))}
            <option value={NEW}>A new contract</option>
          </Select>
        </Field>
        {chosen ? null : (
          <Field label="Name of the new contract" className="sm:col-span-2" hint={newKey ? `Saved as ${newKey}` : undefined}>
            <Input value={newName} placeholder={suggested} onChange={(e) => setNewName(e.target.value)} />
          </Field>
        )}
        <Field label="First day"><Input type="date" value={from} onChange={(e) => setFrom(e.target.value)} /></Field>
        <Field label="Last day"><Input type="date" value={to} onChange={(e) => setTo(e.target.value)} /></Field>
        {kind === "flat" ? (
          <>
            <Field label="Plan fee" hint="The price of the seats for these days"><Input inputMode="decimal" value={fee} onChange={(e) => setFee(e.target.value)} /></Field>
            <Field label="Extra usage" hint="Billed on top, if any"><Input inputMode="decimal" value={extra} onChange={(e) => setExtra(e.target.value)} /></Field>
          </>
        ) : (
          <Field label="Amount"><Input inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} /></Field>
        )}
        <Field label="Currency">
          <Select value={shownCurrency} onChange={(e) => setCurrency(e.target.value)}>
            {[...new Set([...currencies, shownCurrency])].map((c) => (
              <option key={c}>{c}</option>
            ))}
          </Select>
        </Field>
        <div className="sm:col-span-2"><FormError error={add.error} /></div>
        <div className="flex justify-end gap-2 sm:col-span-2">
          <Button onClick={() => onOpenChange(false)}>Cancel</Button>
          <Button variant="primary" type="submit" disabled={!provider || !from || !to || !billAmount || (!chosen && !newKey) || add.isPending}>Add the bill</Button>
        </div>
      </form>
    </Dialog>
  );
}
