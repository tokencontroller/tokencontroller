import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import { api } from "@/api/endpoints";
import { Amount, AsOf, SpendCost } from "@/components/controls";
import { Badge, LabelBadge } from "@/components/ui/badge";
import { buttonClass } from "@/components/ui/button";
import { ErrorBox, Kpi, KpiRow, Loading, Note, PageHeader, Section, linkClass } from "@/components/ui/display";
import { DataTable } from "@/components/ui/table";
import { additions } from "@/lib/additions";
import { Segmented } from "@/components/ui/tabs";
import { describeFilter, formatRange, lastMonth, thisMonth, counted } from "@/lib/format";
import { fromDecimal, money as moneyOf, nanosOf, sum, toDecimal } from "@/lib/money";
import { checkRows, shownCostHint } from "@/lib/sessions";
import { useMe, usePeople } from "@/lib/queries";
import type { Contract, CostRow } from "@/api/contract";
import { NameOrSend } from "./bills-sign-in";
import { hasRole } from "@/lib/roles";
import { today } from "@/lib/today";

// Docs: How it works. The cost of what you may view this month (or last), as
// of now, with what of it ran on a plan; the checks of the bills of that
// month; open deviations. A new organization first sees its first steps.
export function OverviewPage(): ReactNode {
  const me = useMe();
  const orgManager = hasRole(me.person, "org_manager");
  const [month, setMonth] = useState<"this" | "last">("this");
  const range = month === "this" ? thisMonth(today()) : lastMonth(today());
  const reconciliation = useQuery({ queryKey: ["reconciliation"], queryFn: api.reconciliation, enabled: orgManager });
  const contracts = useQuery({ queryKey: ["contracts"], queryFn: api.contracts, enabled: orgManager });
  const titleOf = (key: string) => contracts.data?.find((c) => c.key === key)?.title ?? key;
  // Docs: Bills > A Claude sign-in's contract. Usage on a sign-in's own
  // contract that nobody named yet: no bill covers it, so it counts on top
  // of the bills until an org manager names it or sends it to the seat plan
  // (onboarding round 8). Only a prompt; the figures stay as they are.
  const byContract = useQuery({ queryKey: ["overview-cost", "contract", range], queryFn: () => api.cost({ ...range, by: "contract" }), enabled: orgManager });
  const unnamed = unnamedSignIns(contracts.data ?? [], byContract.data?.rows ?? []);
  const cost = useQuery({ queryKey: ["overview-cost", range], queryFn: () => api.cost({ ...range, by: "label" }) });
  const byProject = useQuery({ queryKey: ["overview-deviation", "project", range], queryFn: () => api.deviation({ ...range, by: "project" }), enabled: hasRole(me.person, "people_manager") });
  const byFeature = useQuery({ queryKey: ["overview-deviation", "feature", range], queryFn: () => api.deviation({ ...range, by: "feature" }), enabled: hasRole(me.person, "people_manager") });
  const mine = useQuery({ queryKey: ["overview-deviation", "person", range], queryFn: () => api.deviation({ ...range, filter: { person: me.person.email } }) });
  const open = useQuery({ queryKey: ["sessions", "open"], queryFn: () => api.sessions({ filter: { person: me.person.email } }) });
  const deviations = [...(byProject.data?.rows ?? []), ...(byFeature.data?.rows ?? []), ...(mine.data?.rows ?? [])].filter((r) => r.deviation !== null && r.deviation !== undefined && !r.favourable);
  // Deviation reports come in the organization's reporting currency, all three the same.
  const deviationCurrency = (mine.data ?? byProject.data ?? byFeature.data)?.currency;
  const shownIn = open.data?.shown_currency ?? "USD";
  const toCheck = checkRows(open.data?.sessions.filter((s) => s.submitted === "open" || s.submitted === "rejected") ?? [], shownIn);
  const name = me.person.name.split(" ")[0] ?? "";
  const lineOf = (label: string) => cost.data?.rows.find((r) => r.key === label)?.amount ?? "0.00";
  const checks = (reconciliation.data ?? []).filter((r) => r.from >= range.from && r.to <= range.to);
  const onAPlan = cost.data && Number(cost.data.on_a_plan) > 0 ? cost.data.on_a_plan : null;
  // What the bills of these days came to, beside the cost of the messages:
  // only when every check is in the report's currency, never € and $ added up.
  const billed = cost.data && checks.length && checks.every((r) => r.currency === cost.data.currency) ? toDecimal(sum(checks.map((r) => fromDecimal(r.bill, r.currency)), cost.data.currency)) : null;
  // The headline is the money the organization pays for these days: what
  // the bills charged, or the cost and fees (each message once, plan usage
  // inside its fee, plus usage no bill covers yet) when that is larger.
  // Usage at the price table stands under it: a big "Cost 9.13" over 812
  // billed reads as if almost nothing was spent.
  const withFees = cost.data && billed !== null ? cost.data.with_fees : null;
  const beyondBills = cost.data && withFees !== null && billed !== null && nanosOf(fromDecimal(withFees, cost.data.currency)) > nanosOf(fromDecimal(billed, cost.data.currency));
  const paid = beyondBills ? withFees : billed;
  const bills = checks.length === 1 ? "1 bill" : `${String(checks.length)} bills`;
  return (
    <>
      <PageHeader
        title={name ? `Hello, ${name}` : "Hello"}
        lead={`${me.organization.name} · ${formatRange(range.from, range.to)}`}
        meta={cost.data ? <AsOf at={cost.data.as_of} /> : null}
        actions={<Segmented label="Month" value={month} onValueChange={setMonth} options={[{ value: "this", label: "This month" }, { value: "last", label: "Last month" }]} />}
      />
      {orgManager ? <FirstSteps signInToName={Boolean(byContract.data && contracts.data && unnamed.length)} /> : null}
      {cost.error ? <ErrorBox error={cost.error} /> : null}
      {cost.data?.missing_rate ? <Note tone="exception">{cost.data.missing_rate}</Note> : null}
      {!cost.data ? (
        <Loading />
      ) : (
        <>
          <KpiRow>
            {paid !== null ? (
              <Kpi hero label={beyondBills ? "Cost and fees" : "Billed"} value={<Amount value={paid} currency={cost.data.currency} />} note={
                  <>
                    {beyondBills ? <>Billed <Amount value={billed} currency={cost.data.currency} /> in {bills}, plus usage no bill covers yet</> : <>In {bills}</>}
                    <span className="block">Usage at the price table <Amount value={cost.data.total} currency={cost.data.currency} />{onAPlan ? <>, on a plan <Amount value={onAPlan} currency={cost.data.currency} /></> : null}</span>
                  </>
                }
                hint="The money these days cost you: what the providers billed, with usage no bill covers yet, such as a month whose bill has not come. Usage at the price table is what the messages would cost there; a seat plan's fee pays for its usage, and Checks shows each bill against its messages."
              />
            ) : (
              <Kpi hero label="Cost" value={<Amount value={cost.data.total} currency={cost.data.currency} />} note={onAPlan ? <>On a plan <Amount value={onAPlan} currency={cost.data.currency} /></> : "Messages at the price table"}
                hint="What the messages you may view cost at the price table. Once a bill for these days is in, an org manager sees what was billed here instead, and each bill's check under Checks."
              />
            )}
            <Kpi label="Direct" value={<Amount value={lineOf("direct")} currency={cost.data.currency} />} note="On a feature" />
            <Kpi label="Project work" value={<Amount value={lineOf("project overhead")} currency={cost.data.currency} />} note="On a project, no feature; goes to its client" />
            <Kpi label="Organization overhead" value={<Amount value={lineOf("organization overhead")} currency={cost.data.currency} />} note="On no project" tone={Number(lineOf("organization overhead")) > 0 ? "exception" : undefined} />
          </KpiRow>
          {cost.data.count_errors || cost.data.not_priced_models.length ? (
            <Note tone="exception">
              {cost.data.count_errors ? `${counted(cost.data.count_errors, "message")} came without token counts (count errors). ` : ""}
              {cost.data.not_priced_models.length ? `Not priced yet: ${cost.data.not_priced_models.join(", ")}.` : ""} Their cost is not in these figures.
            </Note>
          ) : null}
        </>
      )}
      {orgManager && byContract.data && contracts.data
        ? unnamed.map(({ contract, row }) => (
            <Note key={contract.key} tone="exception">
              <span className="font-medium">Claude Code usage with no bill yet: </span>
              <Amount value={row.amount} currency={byContract.data.currency} />
              {` from ${counted(row.messages, "message")} sent signed in to a Claude organization, under the contract `}
              <span className="font-mono text-small">{contract.key}</span>
              {". Until you say what it is, it counts on top of your bills. Is it your Claude Team or Enterprise plan? Send it there, and the plan's fee pays for it. "}
              <NameOrSend contract={contract} contracts={contracts.data} label="Name or send it" variant="secondary" />
            </Note>
          ))
        : null}
      {orgManager ? <NoPersonTotal /> : null}

      {orgManager && reconciliation.data ? (
        <Section title="Checks" flush hint={`Each bill of ${formatRange(range.from, range.to)} under its contract.`} actions={<Link to="/bills" className={linkClass}>Bills</Link>}>
          {checks.length ? null : <p className="px-5 pb-4 text-small text-muted">No bill for these days yet.</p>}
          <ul className="flex flex-col text-body" aria-label="Checks">
            {byContract.data
              ? unnamed.map(({ contract, row }) => (
                  <li key={contract.key} className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-line px-5 py-2.5 first:border-t-0">
                    <span className="min-w-0 flex-1 truncate font-medium">{contract.key}</span>
                    <Badge>Claude sign-in</Badge>
                    <Badge tone="exception">no bill</Badge>
                    <span className="text-small text-muted">usage <Amount value={row.amount} currency={byContract.data.currency} /></span>
                    <span className="w-28 text-right"><NameOrSend contract={contract} contracts={contracts.data ?? []} /></span>
                  </li>
                ))
              : null}
            {checks.map((r) => (
              <li key={r.bill_id} className="flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-line px-5 py-2.5 first:border-t-0">
                <span className="min-w-0 flex-1 truncate font-medium">{titleOf(r.contract)}</span>
                {r.contract_kind === "flat" ? <Badge tone="accent">flat</Badge> : null}
                {r.a_message_is_wrong ? <Badge tone="exception">a message is wrong</Badge> : null}
                <span className="text-small text-muted">
                  {/* Covered where a fee was paid and nothing is left unexplained; else what no message explains. */}
                  {r.covered !== null && r.covered !== undefined && (r.contract_kind === "flat" || Number(r.unexplained) <= 0) ? <>covered <Amount value={r.covered} currency={r.currency} /></> : <>no message explains <Amount value={r.unexplained} currency={r.currency} /></>}
                </span>
                <span className="w-28 text-right font-medium">
                  <Amount value={r.bill} currency={r.currency} />
                  {r.invoiced_currency !== r.currency ? <span className="block text-caption text-muted">Invoiced <Amount value={r.invoiced} currency={r.invoiced_currency} /></span> : null}
                </span>
              </li>
            ))}
          </ul>
        </Section>
      ) : null}

      {orgManager ? <ToInvoice range={range} uncovered={checks.length === 0 ? true : billed === null ? null : Boolean(beyondBills)} takeable={checks.filter((r) => r.contract_kind !== "flat" && Number(r.same_provider_no_contract) > 0).map((r) => titleOf(r.contract))} /> : null}

      <Section title="Open deviations" flush hint="Plan minus cost where it is negative, in the same range. Positive is favourable.">
        <DataTable
          caption="Open deviations"
          rows={deviations}
          rowKey={(r) => describeFilter(r.filter)}
          empty="No unfavourable deviations in this range."
          columns={[
            { key: "filter", header: "Filter", cell: (r) => <span className="font-medium">{describeFilter(r.filter)}</span> },
            { key: "plan", header: "Plan", align: "right", wide: true, cell: (r) => <Amount value={r.plan} currency={deviationCurrency} /> },
            { key: "cost", header: "Cost", align: "right", wide: true, cell: (r) => <Amount value={r.cost} currency={deviationCurrency} /> },
            { key: "deviation", header: "Deviation", align: "right", cell: (r) => <span className="font-medium text-exception"><Amount value={r.deviation} currency={deviationCurrency} signed /></span> },
            { key: "label", header: "Label", cell: (r) => (r.label ? <Badge>{r.label}</Badge> : null) },
          ]}
        />
      </Section>

      <Section title="Your sessions to check" hint={shownCostHint(me.organization.reporting_currency, shownIn)} actions={<Link to="/sessions" className={toCheck.length ? buttonClass("primary", "sm") : linkClass}>Check and submit</Link>}>
        {open.data ? (
          toCheck.length ? (
            <ul className="-mx-5 flex flex-col text-body">
              {toCheck.map((row) =>
                row.kind === "session" ? (
                  <li key={row.session.session_id} className="flex flex-wrap items-center gap-2 border-t border-line px-5 py-2.5 first:border-t-0">
                    <span className="min-w-0 flex-1 truncate">{row.session.summary}</span>
                    {row.session.parts.map((p) => <LabelBadge key={p.fraction + p.label} label={p.label} />)}
                    <span className="w-24 text-right"><Amount value={row.session.shown_cost} currency={shownIn} /></span>
                  </li>
                ) : (
                  <li key={`agent:${row.agent}`} className="flex flex-wrap items-center gap-2 border-t border-line px-5 py-2.5 first:border-t-0">
                    <span className="min-w-0 flex-1 truncate">
                      {row.agent} <span className="text-muted">· {row.sessions} sessions</span>
                    </span>
                    <span className="w-24 text-right"><Amount value={row.cost} currency={shownIn} /></span>
                  </li>
                ),
              )}
            </ul>
          ) : (
            <p className="text-small text-muted">Nothing to check.</p>
          )
        ) : (
          <Loading />
        )}
      </Section>
      {additions.parts.OverviewNote ? <additions.parts.OverviewNote /> : null}
    </>
  );
}

/**
 * A sign-in's own contracts that nobody named or sent yet and that hold usage
 * in the range, with their row of the cost report by contract.
 */
function unnamedSignIns(contracts: Contract[], rows: CostRow[]): { contract: Contract; row: CostRow }[] {
  return contracts.flatMap((contract) => {
    const row = rows.find((r) => r.key === contract.key);
    return contract.signed_in && !contract.title && row && row.messages > 0 ? [{ contract, row }] : [];
  });
}

/** One first step: done when the organization's own data says so. */
interface Step {
  title: string;
  detail: string;
  done: boolean;
  action: ReactNode;
}

/** Where the overview remembers that the first steps were put away, per organization. */
const stepsHiddenKey = (organization: string) => `tc-first-steps-hidden-${organization}`;
/** Where it remembers that this browser saw them unfinished. */
const stepsSeenKey = (organization: string) => `tc-first-steps-seen-${organization}`;

// Docs: Overview, quick start. Until each step is done from real data, a new
// organization sees what leads to its first number. Usage, a bill, tags and
// the people whose work it is. Once all four are done, someone who saw the
// steps unfinished gets a done panel that points to the first report and
// stays until hidden: it never vanishes on its own when the first message
// arrives. An organization that was never unfinished here sees none.
// Docs: People, spend on no person. Telemetry whose agent named no member,
// all of it so far: People says whose it may be.
/** Why messages are on no person: no member named, or a member the token they came with could not name, counted apart. */
function namedWhom(messages: number, refused: number): string {
  if (refused === 0) return "Their agents named no member.";
  const claim = "a member with a token of their own, which the token they came with cannot name";
  if (refused >= messages) return `Their agents named ${claim}.`;
  return `${String(refused)} named ${claim}; the other ${String(messages - refused)} named no member.`;
}

function NoPersonTotal() {
  const telemetry = useQuery({ queryKey: ["telemetry-people"], queryFn: api.telemetryPeople });
  const data = telemetry.data;
  if (!data?.no_person_messages) return null;
  return (
    <Note tone="exception">
      <span className="font-medium">On no person: </span>
      {`${counted(data.no_person_messages, "message")} so far, `}
      <SpendCost cost={data.no_person_cost} messages={data.no_person_messages} notPriced={data.no_person_not_priced} currency={data.currency} inline />
      {`. ${namedWhom(data.no_person_messages, data.no_person_claims_refused)} `}
      <Link to="/people" hash="no-person" className={linkClass}>Say whose they are</Link>
    </Note>
  );
}

function FirstSteps({ signInToName }: { signInToName: boolean }) {
  const me = useMe();
  const [hidden, setHidden] = useState(() => localStorage.getItem(stepsHiddenKey(me.organization.id)) === "1");
  const sessions = useQuery({ queryKey: ["first-steps", "sessions"], queryFn: () => api.sessions() });
  const bills = useQuery({ queryKey: ["bills"], queryFn: api.bills });
  const tags = useQuery({ queryKey: ["tags"], queryFn: api.tags });
  const people = usePeople();
  if (!sessions.data || !bills.data || !tags.data || !people.data) return null;
  const steps: Step[] = [
    {
      title: "Send usage",
      detail: "Connect an agent with the Claude Code mod, tc or telemetry, or send your own app's AI API calls with a service token. Telemetry and the API show up at once; the mod and tc send on submit.",
      done: sessions.data.sessions.length > 0,
      action: (
        <span className="flex flex-wrap gap-x-3">
          <a href="https://docs.tokencontroller.com/collect/" target="_blank" rel="noreferrer" className={linkClass}>Choose a collector</a>
          <a href="https://docs.tokencontroller.com/collect/token-entries/" target="_blank" rel="noreferrer" className={linkClass}>Use the API</a>
        </span>
      ),
    },
    {
      title: "Add a bill",
      detail: "Type in a seat plan's bill, upload an invoice or a cost export (Anthropic Console, AWS, Google Cloud, Azure), or connect a provider's API. Each bill is checked against its usage.",
      done: bills.data.length > 0,
      action: <Link to="/bills" className={linkClass}>Bills</Link>,
    },
    {
      title: "Tag the work",
      detail: "Add your clients, projects or features, so cost lands on them.",
      done: tags.data.some((t) => t.name !== "contract" && t.values.length > 0),
      action: <Link to="/tags" className={linkClass}>Tags</Link>,
    },
    {
      title: "Invite your team",
      detail: "Invite people one by one or import a CSV file with their teams. Their invite says what they need to do: nothing to install once your agents send telemetry, otherwise how to connect.",
      done: people.data.length > 1,
      action: <Link to="/people" className={linkClass}>People</Link>,
    },
  ];
  const done = steps.filter((s) => s.done).length;
  if (hidden) return null;
  if (done < steps.length) localStorage.setItem(stepsSeenKey(me.organization.id), "1");
  else if (localStorage.getItem(stepsSeenKey(me.organization.id)) !== "1") return null;
  const hide = () => {
    localStorage.setItem(stepsHiddenKey(me.organization.id), "1");
    setHidden(true);
  };
  if (done === steps.length) {
    return (
      <Section title="First steps" badge={<Badge tone="posted">{`${String(done)} of ${String(steps.length)} done`}</Badge>} actions={<button type="button" className={linkClass} onClick={hide}>Hide</button>}>
        <p className="text-body">
          {/* While a Claude sign-in waits to be named, that is the next step, not To invoice (onboarding round 9). */}
          {signInToName ? (
            <>
              Usage, a bill, tags and your team are in. Next: say what your Claude sign-in is, in the orange note below (<i>Name or send it</i>), so its usage counts under your plan instead of on top of your bills. Then To invoice shows what each client carries.
            </>
          ) : (
            <>
          Usage, a bill, tags and your team are in. Next is To invoice below: what each client carries, with its part of the seat plan fees. It fills once usage reaches a client, which a <Link to="/rules" className={linkClass}>rule</Link> on the repository does; until then it says what is missing. <Link to="/reports" className={linkClass}>Reports</Link> by client show how it adds up. Messages sent from now on add to it as they come.
            </>
          )}
        </p>
      </Section>
    );
  }
  return (
    <Section title="First steps" badge={<Badge>{`${String(done)} of ${String(steps.length)} done`}</Badge>}>
      <ol className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4" aria-label="First steps">
        {steps.map((step, i) => (
          <li key={step.title} className={`flex flex-col gap-1.5 rounded-lg border p-4 ${step.done ? "border-line bg-hover/60" : "border-line-strong"}`}>
            <span className="flex items-center gap-2 text-body font-medium text-ink">
              <span className="num text-muted">{i + 1}</span>
              {step.title}
              {step.done ? <Badge tone="posted">done</Badge> : null}
            </span>
            <span className="text-small text-muted">{step.detail}</span>
            {step.done ? null : <span className="mt-auto pt-1">{step.action}</span>}
          </li>
        ))}
      </ol>
    </Section>
  );
}

/**
 * Each client's line for the invoice (Docs: Reports, what to invoice): its
 * usage that no plan's fee pays, with its part of seat plan and fixed fees
 * and of what no message explains, by the client's name. Usage on a seat
 * plan counts once, inside the fee, so the lines add up to the bills. The
 * row on no client stays internal.
 */
/**
 * `uncovered`: whether usage no bill covers adds to the total (true), it
 * is all billed (false), or bills in other currencies leave it open (null).
 */
function ToInvoice({ range, takeable, uncovered }: { range: { from: string; to: string }; takeable: string[]; uncovered: boolean | null }) {
  const report = useQuery({ queryKey: ["overview-to-invoice", range], queryFn: () => api.cost({ ...range, by: "client" }) });
  if (report.error) return <ErrorBox error={report.error} />;
  const data = report.data;
  const rows = data?.rows.filter((r) => r.with_fees !== null && r.with_fees !== undefined) ?? [];
  const clients = rows.filter((r) => r.key !== null && r.key !== undefined).toSorted((a, b) => Number(b.with_fees) - Number(a.with_fees));
  if (!data) return null;
  // Nothing on a client yet: say the step that puts usage there, so the
  // section first steps point to is never missing (onboarding round 7).
  if (!clients.length) {
    return (
      <Section title="To invoice" hint={`What each client carries for ${formatRange(range.from, range.to)}, with its part of seat plan and fixed fees.`} actions={<Link to="/rules" className={linkClass}>Rules</Link>}>
        <p className="text-body">No usage on a client yet.</p>
        <p className="mt-1 text-small text-muted">
          Add a rule that puts usage on a client, such as all sessions in a repository on a project of that client, under <Link to="/rules" className={linkClass}>Rules</Link>. It also applies to usage since the cutoff, and each client&apos;s line then shows here.{" "}
          {Number(data.with_fees) !== 0 ? <>Until then everything stays internal, on no client: <Amount value={data.with_fees} currency={data.currency} />.</> : null}
        </p>
      </Section>
    );
  }
  const internal = rows.find((r) => r.key === null || r.key === undefined);
  const money = (value: string | null | undefined) => <Amount value={value ?? null} currency={data.currency} />;
  const add = (parts: (string | null | undefined)[]) => toDecimal(sum(parts.map((part) => fromDecimal(part ?? "0", data.currency)), data.currency));
  const less = (whole: string, part: string | null | undefined) => toDecimal(moneyOf(nanosOf(fromDecimal(whole, data.currency)) - nanosOf(fromDecimal(part ?? "0", data.currency)), data.currency));
  // Each line is rounded to the cent on its own and the total adds up the
  // exact amounts, so a calculator can be a cent off: say so, as Reports does.
  const shownLines = [...clients, ...(internal && Number(internal.with_fees) !== 0 ? [internal] : [])];
  const linesMissTotal = add(shownLines.map((r) => r.with_fees)) !== add([data.with_fees]);
  return (
    <Section title="To invoice" flush hint={`What each client carries for ${formatRange(range.from, range.to)}: its usage that no plan pays for, at the price table, with its part of seat plan and fixed fees. Usage on a seat plan is paid by the plan's fee, so it counts once, inside the fee. Reports by client show how each fee was divided.`} actions={<Link to="/reports" className={linkClass}>Reports</Link>}>
      <DataTable
        caption="To invoice"
        rows={clients}
        rowKey={(r) => r.key ?? ""}
        columns={[
          { key: "client", header: "Client", cell: (r) => <span className="font-medium">{r.title ?? r.key}</span> },
          { key: "usage", header: "Usage beyond plans", align: "right", wide: true, cell: (r) => money(less(r.amount, r.paid_by_fees)) },
          { key: "fees", header: "Fees", align: "right", wide: true, cell: (r) => money(add([r.seat_fees, r.unexplained_bills])) },
          { key: "invoice", header: "To invoice", align: "right", cell: (r) => <span className="font-medium">{money(r.with_fees)}</span> },
        ]}
      />
      {internal && Number(internal.with_fees) !== 0 ? (
        <div className="border-t border-line px-5 py-2.5 text-small text-muted">
          <p className="flex justify-between gap-3">
            <span>No client (internal)</span>
            {money(internal.with_fees)}
          </p>
          {Number(internal.unexplained_bills ?? "0") > 0 ? (
            <p className="mt-1 text-caption">
              Holds <Amount value={internal.unexplained_bills ?? null} currency={data.currency} /> of bills that no message explains, such as the provider&apos;s chat app or a script that reports no usage.{" "}
              {/* Name the button only where a card offers it (onboarding round 8). */}
              {takeable.length ? (
                <>
                  The {takeable.join(" and ")} {takeable.length === 1 ? "card" : "cards"} under <Link to="/bills" className={linkClass}>Bills</Link> {takeable.length === 1 ? "shows" : "show"} messages with no contract: choose <i>Put these on</i>, and they count on the client a <Link to="/rules" className={linkClass}>rule</Link> gives them. The rest stays internal.
                </>
              ) : (
                <>No agent reported the usage behind it, so it stays internal, on no client. If one of your agents should have, connect it; otherwise there is nothing to do.</>
              )}
            </p>
          ) : null}
        </div>
      ) : null}
      <p className="flex justify-between gap-3 border-t border-line px-5 py-2.5 text-small">
        {/* "plus usage no bill covers yet" only when there is some (onboarding round 9). */}
        <span>{uncovered === true ? "All, as billed plus usage no bill covers yet" : uncovered === false ? "All, as billed" : "All"}</span>
        <span className="font-medium">{money(data.with_fees)}</span>
      </p>
      {linesMissTotal ? <p className="px-5 pb-2.5 text-caption text-muted">Each line is rounded to the cent, so the lines can add up to a cent or two more or less than this total of the exact amounts.</p> : null}
    </Section>
  );
}
