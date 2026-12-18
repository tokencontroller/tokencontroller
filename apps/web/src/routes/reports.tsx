import { useMutation, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import type { CostReport, CostRow, Filter } from "@/api/contract";
import { api, type ReportQuery } from "@/api/endpoints";
import { Amount, AsOf, FilterField, RangeControls, asOfParam, useRange } from "@/components/controls";
import { Button } from "@/components/ui/button";
import { CheckField } from "@/components/ui/checkbox";
import { Badge } from "@/components/ui/badge";
import { Card, ErrorBox, Hint, Loading, Note, PageHeader, RowBar, Section } from "@/components/ui/display";
import { Dialog } from "@/components/ui/dialog";
import { Field, FormError, Input, Select } from "@/components/ui/form";
import { DataTable } from "@/components/ui/table";
import { TabPanel, Tabs } from "@/components/ui/tabs";
import { notify } from "@/components/ui/toast";
import { deviationLabelText, describeFilter, describeScope, formatTokens, kindName, labelText } from "@/lib/format";
import { refreshAll, useMe, usePersonName } from "@/lib/queries";

const groupings = [
  { value: "", label: "Nothing: one total" },
  { value: "person", label: "Person" },
  { value: "label", label: "Label" },
  { value: "project", label: "Project" },
  { value: "feature", label: "Feature" },
  { value: "client", label: "Client" },
  { value: "contract", label: "Contract" },
  { value: "team", label: "Team" },
  { value: "department", label: "Department" },
  { value: "agent_harness", label: "Agent harness" },
  { value: "agent_name", label: "Agent name" },
  { value: "model", label: "Model" },
  { value: "day", label: "Day" },
];

// Docs: Reading reports; Deviation and forecast. Every report is the cost of
// a filter over a date range, as of a date. For one grouping the rows add up
// to the total; rows of different groupings overlap and are never summed.
export function ReportsPage(): ReactNode {
  const me = useMe();
  const [tab, setTab] = useState("cost");
  const [range, setRange] = useRange();
  const [filter, setFilter] = useState<Filter>({});
  const [by, setBy] = useState("project");
  const [approved, setApproved] = useState(false);
  const [share, setShare] = useState(false);
  const query: ReportQuery = { from: range.from, to: range.to, asOf: asOfParam(range.asOf), filter, by, approved, share };
  return (
    <>
      <PageHeader title="Reports" lead="Cost of a filter over a range, as of a date." actions={<SaveReport query={query} />} />
      <Card>
      <RangeControls value={range} onChange={setRange}>
        <FilterField value={filter} onChange={setFilter} />
        <Field label="Group by" className="col-span-2 sm:w-48">
          <Select value={by} onChange={(e) => setBy(e.target.value)}>
            {groupings.map((g) => (
              <option key={g.value} value={g.value}>{g.label}</option>
            ))}
          </Select>
        </Field>
      </RangeControls>
      {me.organization.approval || tab === "cost" ? (
        <div className="mt-4 flex flex-wrap gap-x-5 gap-y-2 border-t border-line pt-3">
          {me.organization.approval ? <CheckField checked={approved} onCheckedChange={setApproved} label="Approved messages only" /> : null}
          {tab === "cost" ? <CheckField checked={share} onCheckedChange={setShare} label="Show shares instead of money" /> : null}
        </div>
      ) : null}
      </Card>
      <Tabs
        value={tab}
        onValueChange={setTab}
        tabs={[
          { value: "cost", label: "Cost" },
          { value: "deviation", label: "Deviation" },
          { value: "forecast", label: "Forecast" },
        ]}
      >
        <TabPanel value="cost">{tab === "cost" ? <CostTab query={query} /> : null}</TabPanel>
        <TabPanel value="deviation">{tab === "deviation" ? <DeviationTab query={query} /> : null}</TabPanel>
        <TabPanel value="forecast">{tab === "forecast" ? <ForecastTab query={query} /> : null}</TabPanel>
      </Tabs>
      <SavedReports />
    </>
  );
}

/** The first column's header: the grouping's name, or "Filter" for one total. */
function groupLabel(by: string | undefined): string {
  return by ? (groupings.find((g) => g.value === by)?.label ?? by) : "Filter";
}

/** A row's key as people read it: a name for a person, the docs' word for a label. */
function useKeyText(by: string | undefined): (key: string | null | undefined) => string {
  const personName = usePersonName();
  return (key) => {
    // Every message has a person, if only "no person", so by person the row
    // without one holds only parts of bills: fees and what no message explains.
    if ((key === null || key === undefined) && by === "person") return "Bills, not on a person";
    // Work kept on no client is the agency's own, as the Overview's To invoice says.
    if ((key === null || key === undefined) && by === "client") return "No client (internal)";
    if (key === null || key === undefined) return by ? `no ${by}` : "Total";
    if (by === "person") return personName(key);
    if (by === "label") return labelText[key] ?? key;
    return key;
  };
}

/** Providers as a model row names them, in the words people know. */
const providerNames: Record<string, string> = {
  anthropic: "Anthropic",
  openai: "OpenAI",
  google: "Google",
  github: "GitHub Copilot",
  cursor: "Cursor",
  aws_bedrock: "Amazon Bedrock",
  gcp_vertex: "Agent Platform",
  azure_foundry: "Microsoft Foundry",
  other: "other provider",
};

/** A model row's key, `provider/model` or the model alone, as its model and the provider that charged for it. */
function modelParts(key: string): { model: string; provider: string | null } {
  const slash = key.indexOf("/");
  const provider = slash > 0 ? key.slice(0, slash) : null;
  return provider !== null && provider in providerNames ? { model: key.slice(slash + 1), provider } : { model: key, provider: null };
}

/**
 * Rows by model with one model's providers side by side: gpt-5.1-codex from
 * OpenAI, through GitHub Copilot and with no provider reported are three
 * prices, so three rows, but they read as one model.
 */
function byModelName<T extends { key?: string | null }>(rows: T[]): T[] {
  const sortKey = (row: T) => {
    const parts = modelParts(row.key ?? "");
    return `${parts.model}\u0000${parts.provider ?? ""}`;
  };
  return [...rows].sort((a, b) => (sortKey(a) < sortKey(b) ? -1 : sortKey(a) > sortKey(b) ? 1 : 0));
}

/** A model row's key: the model, with the provider that charged for it beneath. */
function ModelKey({ value }: { value: string }) {
  const { model, provider } = modelParts(value);
  return (
    <span className="inline-flex flex-col items-end sm:items-start">
      {model}
      <span className="text-caption text-muted">{provider === null ? (value.includes("/") ? value : "provider not reported") : providerNames[provider]}</span>
    </span>
  );
}

type SeatFeePlan = CostReport["seat_fee_plans"][number];

/** What a seat plan's fee was spread over, beside the fee: the base, or that its shares are fixed. */
function FeeBase({ plan: p, currency, by }: { plan: SeatFeePlan; currency: string; by: string | undefined }) {
  // The report's grouping names who pays, such as "which team"; ungrouped, plain "who".
  const payer = by ? `which ${groupLabel(by).toLowerCase()}` : "who";
  // Where an unassigned fee stays: on no row of the grouping, such as no team.
  const nowhere = by ? `on no ${groupLabel(by).toLowerCase()}` : "on no one";
  const sent = (people: number | null | undefined) => (people === null || people === undefined ? "" : `, sent by ${String(people)} ${people === 1 ? "person" : "people"}`);
  const over = (what: string) =>
    p.base === null || p.base === undefined ? (
      <>by the cost of {what}</>
    ) : (
      <>spread over <Amount value={p.base} currency={currency} /> of {what}{sent(p.people)}</>
    );
  // Under 5 % of the fee (ADR 0040): a few small runs decide where it goes.
  const metered = p.contract_kind === "metered";
  const thin = p.thin_base ? (
    <span className="block text-exception">
      {metered
        ? "Thin base: the provisioned models' messages cost under 5 % of the fee, so a few small runs decide who carries it. Check the models named on the bill under Bills."
        : p.split === "all_usage"
          ? `Thin base: all usage this month cost under 5 % of the fee, so a few small runs decide ${payer} pays it. All usage still suits a chat-only plan; for a steadier split, such as by headcount, set Fixed shares on the contract under Bills.`
          : `Thin base: the usage is under 5 % of the fee, so a few small runs decide ${payer} pays it. If most seats are used for chat, set All usage or Fixed shares on the contract under Bills.`}
    </span>
  ) : null;
  switch (p.split) {
    case "usage":
      return <>{over(metered ? "the provisioned models' messages" : "its own messages")}{thin}</>;
    case "all_usage":
      return <>{over("all usage, as set for a chat-only plan")}{thin}</>;
    case "fixed":
      // Shares by another grouping than the report's are not divided again
      // by usage (ADR 0047): say where they went, so the row on none does
      // not read as a fee nobody placed.
      return p.fixed_by && sharesElsewhere(p, by) ? (
        <>fixed shares by {p.fixed_by}, whatever the usage. A share goes to a {groupLabel(by).toLowerCase()} only when its {p.fixed_by}&apos;s default tags name one, else it is {nowhere}: group by {p.fixed_by} to see the shares.</>
      ) : (
        <>fixed shares{p.fixed_by ? ` by ${p.fixed_by}` : ""}, whatever the usage</>
      );
    default:
      // A plan set to all usage has no messages of its own by design: what it lacked was any usage at all.
      return metered ? <>no messages of the provisioned models named on the bill: unassigned, on no one</> : p.follows_all_usage ? <>no usage this month: unassigned, {nowhere}</> : <>no messages of its own: unassigned, {nowhere}</>;
  }
}

/** Groupings a fee belongs to no row of, or whose row the share always reaches (its contract). */
const feeOnNoRow = new Set(["model", "day", "label", "agent_harness", "agent_name", "contract"]);

/** A plan whose fixed shares are by another grouping than the report's, such as by client in a report by project. */
function sharesElsewhere(p: SeatFeePlan, by: string | undefined): boolean {
  return p.split === "fixed" && !!p.fixed_by && !!by && by !== p.fixed_by && !feeOnNoRow.has(by);
}

/** A decimal amount with its sign turned, such as `400.00` to `-400.00`. */
function negated(value: string): string {
  return value.startsWith("-") ? value.slice(1) : `-${value}`;
}

/** What a plan's fee already pays, with the minus the page shows, so the CSV columns add up as the page does. */
function minusInCsv(value: string): string {
  return Number(value) === 0 ? value : negated(value);
}

function CostTab({ query }: { query: ReportQuery }) {
  const me = useMe();
  const report = useQuery({ queryKey: ["report-cost", query], queryFn: () => api.cost(query) });
  const keyText = useKeyText(query.by);
  if (report.error) return <ErrorBox error={report.error} />;
  if (!report.data) return <Loading />;
  const data = report.data;
  // Seat plan fees stand beside the cost, never in it: a column where the
  // grouping can hold them, else one line under the total.
  const fees = Number(data.seat_fees) !== 0;
  // Provisioned throughput on a cloud bill is a fixed fee too (ADR 0043):
  // with one, the column says "Fixed fees", as seat plans are not all.
  const provisioned = data.seat_fee_plans.some((p) => p.contract_kind === "metered");
  const feeTitle = provisioned ? "Fixed fees" : "Seat plan fees";
  // The messages a fixed fee paid for: on a seat plan, or on a provisioned model a cloud bill names.
  const paidTitle = provisioned ? "In a fixed fee" : "On a plan, in its fee";
  const feeColumn = fees && data.rows.some((r) => r.seat_fees !== null && r.seat_fees !== undefined);
  const shareText = (value: string) => `${(Number(value) * 100).toFixed(1)} %`;
  // Fixed shares by another grouping, such as by client in a report by project: named on the row with none.
  const elsewhere = [...new Set(data.seat_fee_plans.filter((p) => sharesElsewhere(p, query.by)).map((p) => p.fixed_by ?? ""))];
  // What bills have that no message explains, such as a pay-as-you-go bill
  // with no usage sent: beside the cost too, on its contract's row.
  const open = Number(data.unexplained_bills) !== 0;
  const openColumn = open && data.rows.some((r) => r.unexplained_bills !== null && r.unexplained_bills !== undefined);
  // Cost, fees and what no message explains together, in money only.
  const withFeesColumn = (feeColumn || openColumn) && data.view === "money";
  // Usage a fixed fee already pays: taken off the cost so it counts once, inside the fee.
  const paidColumn = withFeesColumn && Number(data.paid_by_fees) !== 0;
  // Each row is rounded to the cent on its own; the total adds up the
  // unrounded costs. Say so when the rounded rows miss the total.
  const cents = (value: string) => Math.round(Number(value) * 100);
  const rowsMissTotal =
    data.view === "money" && data.rows.length > 1 && data.rows.reduce((sum, r) => sum + cents(r.amount), 0) !== cents(data.total);
  return (
    <Section title={describeScope(data.filter, me.person)} flush>
      <div className="flex flex-wrap items-baseline gap-x-3 px-5 pb-4">
        <span className="text-figure font-semibold num !text-left">{data.view === "share" ? "100 %" : <Amount value={data.total} currency={data.currency} />}</span>
        <AsOf at={data.as_of} />
      </div>
      <ContractParts report={data} />
      {fees ? (
        <div className="flex flex-wrap items-baseline gap-x-2 px-5 pb-4 text-small text-muted" aria-label={feeTitle}>
          {feeTitle}, not in the cost{" "}
          <span className="font-medium text-ink"><Amount value={data.seat_fees} currency={data.currency} /></span>
          <Hint label={`About ${feeTitle.toLowerCase()}`}>Each month's fee of a seat plan, such as Claude Team or Copilot, goes to each row by its share of the cost of that plan's own messages that month, or as set on the contract under Bills: fixed shares, or all usage for a chat-only plan. A plan with no messages of its own that month, such as idle seats, stays unassigned, on no row, until it gets one of those. Provisioned throughput on a cloud bill is a fixed fee too: it goes to each row by its share of the cost of the messages of the provisioned models named on the bill, and to no one until they are named or in a month without any.</Hint>
          <ul className="w-full" aria-label="Fee per plan">
            {data.seat_fee_plans.map((p) => (
              <li key={`${p.contract} ${p.split}`}>
                <span className="font-mono">{p.contract}</span>{" "}
                {p.contract_kind === "metered" ? <>provisioned throughput{" "}</> : null}
                <span className="text-ink">{data.view === "share" ? shareText(p.fee) : <Amount value={p.fee} currency={data.currency} />}</span>
                {" · "}
                <FeeBase plan={p} currency={data.currency} by={query.by} />
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {open ? (
        <div className="flex flex-wrap items-baseline gap-x-2 px-5 pb-4 text-small text-muted" aria-label="Billed, no message explains">
          Billed, no message explains, not in the cost{" "}
          <span className="font-medium text-ink"><Amount value={data.unexplained_bills} currency={data.currency} /></span>
          <Hint label="About what no message explains">The part of each bill starting in this range that no message accounts for yet, such as a pay-as-you-go bill whose usage was never sent. It is on its contract, and on no row of any other grouping. See each bill's check under Bills.</Hint>
        </div>
      ) : null}
      <MissingRate note={data.missing_rate} />
      {data.count_errors || data.not_priced_models.length ? (
        <div className="px-5 [&>*]:mb-3"><Note tone="exception">
          Not in the total: {data.count_errors ? `${String(data.count_errors)} count errors` : ""}
          {data.count_errors && data.not_priced_models.length ? "; " : ""}
          {data.not_priced_models.length ? `not priced yet: ${data.not_priced_models.join(", ")}` : ""}
          {data.not_priced_yet.messages ? ` (${notPricedText(data.not_priced_yet)})` : ""}.
        </Note></div>
      ) : null}
      <DataTable
        caption="Cost report"
        stack
        csvName={`cost-${data.from}-${data.to}.csv`}
        rows={query.by === "model" ? byModelName(data.rows) : data.rows}
        rowKey={(r) => r.key ?? "none"}
        empty="No cost in this filter and range."
        totals={{
          label: "Total",
          values: { amount: <Amount value={data.total} currency={data.currency} />, ...(feeColumn ? { seat_fees: <Amount value={data.seat_fees} currency={data.currency} /> } : {}), ...(openColumn ? { unexplained_bills: <Amount value={data.unexplained_bills} currency={data.currency} /> } : {}), ...(paidColumn ? { paid_by_fees: <Amount value={negated(data.paid_by_fees)} currency={data.currency} signed /> } : {}), ...(withFeesColumn ? { with_fees: <Amount value={data.with_fees} currency={data.currency} /> } : {}) },
          csv: { amount: data.total, ...(feeColumn ? { seat_fees: data.seat_fees } : {}), ...(openColumn ? { unexplained_bills: data.unexplained_bills } : {}), ...(paidColumn ? { paid_by_fees: minusInCsv(data.paid_by_fees) } : {}), ...(withFeesColumn ? { with_fees: data.with_fees } : {}) },
        }}
        csvAfter={[
          { label: "On a plan", values: { amount: data.on_a_plan } },
          { label: "Metered", values: { amount: data.metered } },
          { label: "No contract", values: { amount: data.no_contract } },
          { label: "Not priced yet", values: { messages: data.not_priced_yet.messages } },
        ]}
        columns={[
          // A value's title on record, such as Acme GmbH, with its key beside it.
          { key: "key", header: groupLabel(query.by), cell: (r) => (r.title ? <span className="inline-flex flex-col items-end sm:items-start">{r.title}<span className="font-mono text-caption text-muted">{keyText(r.key)}</span></span> : query.by === "model" && r.key ? <ModelKey value={r.key} /> : (r.key === null || r.key === undefined) && elsewhere.length && Number(r.seat_fees ?? "0") !== 0 ? <span className="inline-flex flex-col items-end sm:items-start">{keyText(r.key)}<span className="text-caption text-muted">with fees in fixed shares by {elsewhere.join(", ")}</span></span> : keyText(r.key)), csv: (r) => r.key ?? (query.by === "client" ? keyText(r.key) : "") },
          { key: "title", header: "Title", csvOnly: true, cell: () => null, csv: (r) => r.title ?? "" },
          { key: "bar", header: "", wide: true, cell: (r) => <RowBar share={Number(r.share) * 10_000} /> },
          { key: "messages", header: "Messages", align: "right", wide: true, cell: (r) => <span className="num">{r.messages}</span>, csv: (r) => r.messages },
          { key: "amount", header: data.view === "share" ? "Share" : "Cost", align: "right", cell: (r) => (data.view === "share" ? <span className="num">{shareText(r.amount)}</span> : <Amount value={r.amount} currency={data.currency} />), csv: (r) => r.amount },
          ...(feeColumn
            ? [{ key: "seat_fees", header: feeTitle, align: "right" as const, cell: (r: CostRow) => (data.view === "share" ? <span className="num">{shareText(r.seat_fees ?? "0")}</span> : <Amount value={r.seat_fees ?? "0"} currency={data.currency} />), csv: (r: CostRow) => r.seat_fees ?? "" }]
            : []),
          ...(openColumn
            ? [{ key: "unexplained_bills", header: "No message explains", align: "right" as const, cell: (r: CostRow) => (data.view === "share" ? <span className="num">{shareText(r.unexplained_bills ?? "0")}</span> : <Amount value={r.unexplained_bills ?? "0"} currency={data.currency} />), csv: (r: CostRow) => r.unexplained_bills ?? "" }]
            : []),
          ...(paidColumn
            ? [{ key: "paid_by_fees", header: paidTitle, align: "right" as const, cell: (r: CostRow) => (Number(r.paid_by_fees ?? "0") === 0 ? null : <Amount value={negated(r.paid_by_fees ?? "0")} currency={data.currency} signed />), csv: (r: CostRow) => (r.paid_by_fees === null || r.paid_by_fees === undefined ? "" : minusInCsv(r.paid_by_fees)) }]
            : []),
          // Everything the row carries, each message once, such as what to invoice a client.
          ...(withFeesColumn
            ? [{ key: "with_fees", header: "Cost and fees", align: "right" as const, cell: (r: CostRow) => <span className="font-medium"><Amount value={r.with_fees ?? null} currency={data.currency} /></span>, csv: (r: CostRow) => r.with_fees ?? "" }]
            : []),
        ]}
      />
      {rowsMissTotal ? (
        <p className="px-5 pb-4 text-small text-muted">
          Each row is rounded to the cent, so the rows can differ from the total by a few cents. The total adds up the exact costs. The CSV has the figures as shown here; the API's <code>amount_exact</code> has every digit.
        </p>
      ) : null}
    </Section>
  );
}

/** Why the amounts are not in the reporting currency: its exchange rate is not known yet. */
function MissingRate({ note }: { note: string | null | undefined }) {
  if (!note) return null;
  return <div className="px-5 [&>*]:mb-3"><Note tone="exception">{note}</Note></div>;
}

/** The messages not priced yet as people read them: "2 messages; 1.5M input; 50k output". */
function notPricedText(n: CostReport["not_priced_yet"]): string {
  const tokens = Object.entries(n.tokens as Record<string, number>).filter(([, count]) => count > 0);
  return [`${String(n.messages)} message${n.messages === 1 ? "" : "s"}`, ...tokens.map(([kind, count]) => `${formatTokens(count)} ${kindName(kind).toLowerCase()}`)].join("; ");
}

/**
 * On a plan, metered and no contract: the total split by the kind of
 * contract its messages ran under. On a plan is already paid by its fee.
 */
function ContractParts({ report: r }: { report: CostReport }) {
  const parts = [
    { label: "On a plan", value: r.on_a_plan },
    { label: "Metered", value: r.metered },
    { label: "No contract", value: r.no_contract },
  ].filter((p) => Number(p.value) !== 0);
  if (!parts.some((p) => p.label !== "Metered")) return null;
  return (
    <div className="flex flex-wrap gap-x-5 gap-y-1 px-5 pb-4 text-small" aria-label="By kind of contract">
      {parts.map((p) => (
        <span key={p.label} className={p.label === "No contract" ? "text-exception" : "text-muted"}>
          {p.label}{" "}
          <span className="font-medium text-ink">{r.view === "share" ? `${(Number(p.value) * 100).toFixed(1)} %` : <Amount value={p.value} currency={r.currency} />}</span>
        </span>
      ))}
    </div>
  );
}

function DeviationTab({ query }: { query: ReportQuery }) {
  const me = useMe();
  const report = useQuery({ queryKey: ["report-deviation", query], queryFn: () => api.deviation(query) });
  const keyText = useKeyText(query.by);
  if (report.error) return <ErrorBox error={report.error} />;
  if (!report.data) return <Loading />;
  const data = report.data;
  return (
    <Section title={describeScope(data.filter, me.person)} flush hint={<>Deviation is plan minus cost. Positive is favourable. <AsOf at={data.as_of} /></>}>
      <MissingRate note={data.missing_rate} />
      <DataTable
        caption="Deviation report"
        stack
        csvName={`deviation-${data.from}-${data.to}.csv`}
        rows={data.rows}
        rowKey={(r) => r.key ?? "none"}
        empty="Nothing in this filter and range."
        columns={[
          { key: "key", header: groupLabel(query.by), cell: (r) => keyText(r.key), csv: (r) => r.key ?? "" },
          { key: "plan", header: "Plan", align: "right", cell: (r) => (r.plan ? <Amount value={r.plan} currency={data.currency} /> : <span className="text-muted">no plan</span>), csv: (r) => r.plan ?? "" },
          { key: "cost", header: "Cost", align: "right", cell: (r) => <Amount value={r.cost} currency={data.currency} />, csv: (r) => r.cost },
          {
            key: "deviation",
            header: "Deviation",
            align: "right",
            cell: (r) => (r.deviation ? <span className={r.favourable ? "text-posted" : "text-exception"}><Amount value={r.deviation} currency={data.currency} signed /></span> : null),
            csv: (r) => r.deviation ?? "",
          },
          { key: "label", header: "Label", cell: (r) => (r.label ? <Badge>{deviationLabelText[r.label] ?? r.label}</Badge> : ""), csv: (r) => r.label ?? "" },
        ]}
      />
    </Section>
  );
}

function ForecastTab({ query }: { query: ReportQuery }) {
  const me = useMe();
  const report = useQuery({ queryKey: ["report-forecast", query], queryFn: () => api.forecast(query) });
  const keyText = useKeyText(query.by);
  if (report.error) return <ErrorBox error={report.error} />;
  if (!report.data) return <Loading />;
  const data = report.data;
  return (
    <Section title={describeScope(data.filter, me.person)} flush hint="Where cost is heading in this range, from the cost per day of the three ranges of its length before it. Nothing is stored.">
      <MissingRate note={data.missing_rate} />
      <DataTable
        caption="Forecast report"
        stack
        rows={data.rows}
        rowKey={(r) => r.key ?? "none"}
        empty="No cost in the ranges before this one."
        columns={[
          { key: "key", header: groupLabel(query.by), cell: (r) => keyText(r.key) },
          ...[0, 1, 2].map((i) => ({
            key: `past${String(i)}`,
            header: data.rows[0]?.past[i] ? `${data.rows[0].past[i].from.slice(5)} – ${data.rows[0].past[i].to.slice(5)}` : "",
            align: "right" as const,
            wide: true,
            cell: (r: (typeof data.rows)[number]) => <Amount value={r.past[i]?.cost ?? null} currency={data.currency} missing="" />,
          })),
          { key: "forecast", header: "Forecast", align: "right", cell: (r) => <Amount value={r.forecast} currency={data.currency} /> },
        ]}
      />
    </Section>
  );
}

/** Saves the report on screen for the organization: a button in the page header and its dialog. */
function SaveReport({ query }: { query: ReportQuery }) {
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");
  const save = useMutation({
    mutationFn: () => api.saveReport({ name, from: query.from, to: query.to, filter: query.filter ?? {}, ...(query.by ? { by: query.by } : {}) }),
    onSuccess: async () => {
      await refreshAll();
      notify("Report saved", name);
      setName("");
      setOpen(false);
    },
  });
  return (
    <>
      <Button variant="primary" onClick={() => setOpen(true)}>Save report</Button>
      <Dialog open={open} onOpenChange={setOpen} title="Save this report" description="Everyone sees it with the cost their grants cover.">
        <form
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate();
          }}
        >
          <Field label="Report name"><Input value={name} onChange={(e) => setName(e.target.value)} /></Field>
          <FormError error={save.error} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setOpen(false)}>Cancel</Button>
            <Button type="submit" variant="primary" disabled={!name.trim() || save.isPending}>Save this report</Button>
          </div>
        </form>
      </Dialog>
    </>
  );
}

/** The organization's saved reports, when there are any. */
function SavedReports() {
  const saved = useQuery({ queryKey: ["saved-reports"], queryFn: api.savedReports });
  if (!saved.data?.length) return null;
  return (
    <Section title="Saved reports" hint="A filter, a grouping and a range, kept for the organization.">
      <ul className="-mx-5 flex flex-col text-body">
        {saved.data.map((r) => (
          <li key={r.id} className="border-t border-line px-5 py-2.5 first:border-t-0">
            <span className="font-medium">{r.name}</span> <span className="text-small text-muted">· {describeFilter(r.filter)}{r.by ? ` by ${r.by}` : ""}{r.from && r.to ? ` · ${r.from} to ${r.to}` : ""}</span>
          </li>
        ))}
      </ul>
    </Section>
  );
}
