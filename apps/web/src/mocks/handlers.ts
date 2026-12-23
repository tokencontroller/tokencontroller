// Mock answers for every call in `src/api/endpoints.ts`, used in development,
// unit tests, Playwright journeys and screenshots. They mirror the service's
// handlers in apps/server/src: the same status codes and access rules. State
// lives in sessionStorage so a reload keeps it.

import { http, HttpResponse, type HttpHandler, type HttpResponseResolver } from "msw";
import { addedMocks } from "@/additions/mocks";
import type {
  CostReport,
  ImportRow,
  PriceConnection,
  DeviationReport,
  ForecastReport,
  Member,
  NewOrganization,
  NewRule,
  Role,
  Rule,
  SignUpRequest,
  SignUpWithLink,
  Tags,
  TicketMapping,
  UnmatchedId,
} from "@/api/contract";
import { filterFromText } from "@/lib/format";
import { enterpriseHandlers, mockEdition } from "./enterprise";
import {
  acceptedFor,
  canSee,
  contains,
  contractOf,
  costOf,
  days,
  dec,
  decFull,
  feeParts,
  type FeePart,
  filterKey,
  fullTags,
  labelOf,
  lines,
  messageCost,
  parseDec,
  planOf,
  sentWithApiKey,
  sessionView,
  splitOf,
  submittedOf,
  visibleLines,
  type Line,
  type Window,
} from "./fold";
import { type CsvBill, describeProblem, readBillCsv } from "./bill-csv";
import { readUsageCsv, usageSessions } from "./usage-csv";
import { createDb, TODAY, type Db, type MockBill, type MockEstimate, type MockSession, type MockValue } from "./seed";

const KEY = "tc-mock-db-2";
let memory: Db | null = null;

function load(): Db {
  if (memory) return memory;
  try {
    const saved = sessionStorage.getItem(KEY);
    if (saved) {
      memory = JSON.parse(saved) as Db;
      return memory;
    }
  } catch {
    // No storage in this context; start fresh.
  }
  memory = createDb();
  return memory;
}

function save(db: Db): void {
  memory = db;
  try {
    sessionStorage.setItem(KEY, JSON.stringify(db));
  } catch {
    // Keep it in memory only.
  }
}

export function resetMockDb(): void {
  memory = createDb();
  save(memory);
}

/** The model the seed prices, as `seed.ts` names it. */
const SEED_MODEL = "claude-sonnet-4-5";
const API = "/api/v1";

function error(status: number, code: string, message: string) {
  return HttpResponse.json({ error: code, message }, { status });
}

function nextId(db: Db, prefix: string): string {
  db.nextId += 1;
  return `${prefix}_${String(db.nextId)}`;
}

const now = () => `${TODAY}T12:00:00Z`;

// Whether an id row on no person carries one of these ids (lower case),
// as its own id or one of the others its messages sent.
function carries(u: UnmatchedId, ids: string[]): boolean {
  return [u.id, ...u.also.map((a) => a.slice(a.indexOf("=") + 1))].some((id) => ids.includes(id.toLowerCase()));
}

type Ctx = { db: Db; me: Member; url: URL; params: Record<string, string>; request: Request };

const rank: Record<Role, number> = { agent_manager: 1, people_manager: 2, org_manager: 3 };

/** A handler that needs a signed-in member; `role` is the least role it needs. */
function member(handler: (ctx: Ctx) => Response | Promise<Response>, role?: Role): HttpResponseResolver {
  return async ({ request, params }) => {
    const db = load();
    const me = db.people.find((p) => p.id === db.session);
    if (!me) return error(401, "signed_out", "Sign in to continue.");
    if (role && rank[me.role] < rank[role]) return error(403, "forbidden", "Your grants do not cover this.");
    const result = await handler({ db, me, url: new URL(request.url), params: params as Record<string, string>, request });
    save(db);
    return result;
  };
}

/** What the mock answers of a build's additions get. */
export interface MockKit {
  API: string;
  member: typeof member;
  fail: typeof error;
  now: () => string;
}

/** The mock answers of a build's additions (`src/additions/mocks.ts`). */
export type AddedMocks = (kit: MockKit) => readonly HttpHandler[];

function record(db: Db, kind: string, rec: object, by: string | null, id?: string): string {
  const eventId = id ?? nextId(db, kind.slice(0, 3));
  db.events.push({ id: eventId, kind, record: { kind, ...rec } as unknown as Db["events"][number]["record"], recorded_at: now(), recorded_by: by, supersedes: null });
  return eventId;
}

function organizationOf(db: Db, email: string, sign_up: NewOrganization): Db {
  const name = sign_up.organization_name.trim();
  const founder: Member = {
    id: "f0d0e000-0000-4000-8000-000000000001",
    name: sign_up.name?.trim() ?? "",
    email,
    role: "org_manager",
    attributes: {},
    filters: [],
    other_ids: [],
    status: "invited",
    invited_at: now(),
    invite_sent_at: now(),
    invite_link_shown_at: null,
    joined_at: null,
  };
  return {
    ...db,
    organization: { ...db.organization, sends_telemetry: false, id: "0e000000-0000-4000-8000-000000000002", name, slug: name.toLowerCase().replace(/[^a-z0-9]+/g, "-"), reporting_currency: sign_up.reporting_currency?.toUpperCase() ?? "USD", approval: false, cutoff: null, sign_in_domains: [], created_at: now() },
    people: [founder],
    invites: [],
    tagValues: [],
    attributeValues: [],
    personAttributes: [],
    sessions: [],
    splits: [],
    bills: [],
    // A new organization has no contracts and no rows of its own yet; the managed price rows stay.
    contracts: [],
    contractAssignments: [],
    prices: db.prices.filter((r) => r.source === "managed"),
    connections: [],
    priceConnections: [],
    tagSources: [],
    estimates: [],
    accepted: {},
    shares: [],
    grants: [],
    cutoff: { cutoff: null, event_id: null, frozen_as_of: null, moved_at: null, moved_by: null },
    submissions: [],
    submitRequests: [],
    saved: [],
    tokens: [],
    events: [],
    pendingLink: { token: `link_${founder.id}`, email, start: sign_up.manages ? `/?first_steps=${sign_up.manages}` : "/" },
    session: null,
  };
}

function valueView(v: MockValue) {
  return {
    id: v.id,
    name: v.name,
    key: v.key,
    title: v.title,
    description: v.description,
    source_id: v.source_id,
    source_status: v.source_status,
    defaults: v.defaults as Record<string, never>,
    recorded_at: v.recorded_at,
  };
}

function windowOf(url: URL): Window | Response {
  const from = url.searchParams.get("from") ?? "2026-03-01";
  const to = url.searchParams.get("to") ?? from;
  if (!/^\d{4}-\d{2}-\d{2}$/.test(from) || !/^\d{4}-\d{2}-\d{2}$/.test(to)) return error(400, "bad_request", "from and to are days, YYYY-MM-DD.");
  if (to < from) return error(400, "bad_request", "to is before from.");
  return { from, to };
}

/** The value a line has for a grouping. */
function keyOf(line: Line, by: string): string | null {
  switch (by) {
    case "label":
      // Reports write the label with a space, as the service does.
      return labelOf(line.tags).replace("_", " ");
    case "agent_harness":
      return line.session.agent_harness;
    case "agent_name":
      return line.session.agent_name;
    case "model":
      return line.message.provider ? `${line.message.provider}/${line.message.model}` : line.message.model;
    case "day":
      return line.day;
    case "contract":
      return line.contract?.key ?? null;
    default:
      return line.tags[by] ?? null;
  }
}

function rowFilter(filter: Tags, by: string | null, key: string | null): Tags {
  if (!by || key === null || ["label", "agent_harness", "agent_name", "model", "day"].includes(by)) return filter;
  return { ...filter, [by]: key };
}

function groups(ls: Line[], by: string | null): Map<string | null, Line[]> {
  const out = new Map<string | null, Line[]>();
  for (const l of ls) {
    const key = by ? keyOf(l, by) : null;
    out.set(key, [...(out.get(key) ?? []), l]);
  }
  return new Map([...out.entries()].sort(([a], [b]) => (a === null ? 1 : b === null ? -1 : a.localeCompare(b))));
}

function reportSetup(url: URL) {
  return {
    filter: filterFromText(url.searchParams.get("filter") ?? ""),
    by: url.searchParams.get("by") || null,
    approved: url.searchParams.get("approved") === "true",
    share: url.searchParams.get("view") === "share",
    as_of: url.searchParams.get("as_of") ?? now(),
  };
}

/** Which tags a person may assign: their own sessions, or with assign inside a filter. */
function mayAssign(db: Db, me: Member, s: MockSession): boolean {
  if (s.person === me.email || me.role === "org_manager") return true;
  const tags = fullTags(db, splitOf(db, s).parts[0]?.tags ?? {}, s.person);
  if (me.role === "people_manager" && me.filters.some((f) => contains(tags, f))) return true;
  return db.grants.some((g) => g.person === me.email && g.capability === "assign" && contains(tags, g.filter));
}

/** Runs a rule back over sessions since the cutoff that nobody assigned. */
function runBack(db: Db, rule: Pick<Rule, "signal" | "pattern" | "tag_name" | "key" | "scope">): void {
  if (rule.tag_name === "contract") {
    runBackContract(db, rule);
    return;
  }
  const since = db.cutoff.cutoff ?? "0000-00-00";
  for (const s of db.sessions) {
    if (s.started_at.slice(0, 10) <= since || db.splits.some((x) => x.session_id === s.session_id) || s.ruleTags[rule.tag_name]) continue;
    if (rule.scope !== "organization" && rule.scope !== s.person) continue;
    const signal = signalOf(s, rule.signal);
    if (signal === undefined) continue;
    const match = new RegExp(rule.pattern).exec(signal);
    if (!match) continue;
    const key = rule.key ?? match.groups?.key ?? match[0];
    if (db.tagValues.some((v) => v.name === rule.tag_name && v.key === key)) s.ruleTags = { ...s.ruleTags, [rule.tag_name]: key };
  }
}

/** A signal of a session as a rule reads it; `agent_harness` and `agent_name` come from the session. */
function signalOf(s: MockSession, name: string): string | undefined {
  if (name === "agent_harness") return s.agent_harness;
  if (name === "agent_name") return s.agent_name ?? undefined;
  // The core reads each message's model; a mock session's contract is the session's, so its first message speaks for it.
  if (name === "model") return s.messages[0]?.model;
  const value = s.signals[name];
  return typeof value === "string" ? value : undefined;
}

// Contract rules run back before the cutoff too: figures as of the cutoff
// stay as they were. A hand assignment wins over any rule.
function runBackContract(db: Db, rule: Pick<Rule, "signal" | "pattern" | "key" | "scope">): void {
  for (const s of db.sessions) {
    if (s.ruleContract || db.contractAssignments.some((a) => a.session_id === s.session_id)) continue;
    if (rule.scope !== "organization" && rule.scope !== s.person) continue;
    const signal = signalOf(s, rule.signal);
    const match = signal === undefined ? null : new RegExp(rule.pattern).exec(signal);
    if (!match) continue;
    const key = rule.key ?? match.groups?.key ?? match[0];
    if (db.contracts.some((c) => c.key === key)) s.ruleContract = key;
  }
}

function contractView(c: Db["contracts"][number]) {
  return { key: c.key, title: c.title, provider: c.provider, kind: c.kind, fee: c.fee === null ? null : dec(c.fee), fee_shares: c.fee_shares ?? null, fee_follows_all_usage: c.fee_follows_all_usage ?? false, signed_in: c.signed_in ?? false };
}

/** Whether a fee rests on a thin base: usage above zero but under 5 % of the fee (core: fees.rs `thin_base`). */
function thinBase(fee: number, base: number): boolean {
  return base > 0 && base * 100 < fee * 5;
}

/** Seat fees per row of a cost report and their total (core: fees_by_tag), or no rows when the grouping holds none. */
function seatFees(db: Db, me: Member, filter: Tags, w: { from: string; to: string }, by: string | null) {
  const selected = feeParts(db).filter((p) => p.on >= w.from && p.on <= w.to && contains(p.tags, filter));
  const beside = besideCost(me, db, selected, filter, w, by);
  const total = beside.total;
  // Each plan's fee and what it was spread over; no base when part of it is hidden.
  const plans = new Map<string, { contract: string; kind: FeePart["kind"]; split: FeePart["split"]; fee: number; base: number; people: Set<string>; hidden: boolean }>();
  for (const p of selected) {
    const id = `${p.contract} ${p.split}`;
    const plan = plans.get(id) ?? { contract: p.contract, kind: p.kind, split: p.split, fee: 0, base: 0, people: new Set<string>(), hidden: false };
    plans.set(id, plan);
    if (!canSee(db, me, p.tags)) {
      plan.hidden = true;
      continue;
    }
    plan.fee += p.nanos;
    plan.base += p.base ?? 0;
    if (p.tags.person) plan.people.add(p.tags.person);
  }
  const seatPlans = (share: boolean) =>
    [...plans.values()]
      .filter((p) => p.fee || !p.hidden)
      .sort((a, b) => `${a.contract} ${a.split}`.localeCompare(`${b.contract} ${b.split}`))
      .map((p) => {
        const open = (p.split === "usage" || p.split === "all_usage") && !p.hidden && !share;
        const fixed = db.contracts.find((c) => c.key === p.contract)?.fee_shares;
        return { contract: p.contract, contract_kind: p.kind, split: p.split, fee: share ? (total ? (p.fee / total).toFixed(6) : "0") : dec(p.fee), fixed_by: p.split === "fixed" ? (fixed?.by ?? null) : null, base: open ? dec(p.base) : null, people: open ? p.people.size : null, thin_base: open && p.kind === "flat" && thinBase(p.fee, p.base), follows_all_usage: db.contracts.find((c) => c.key === p.contract)?.fee_follows_all_usage ?? false };
      });
  return { ...beside, seatPlans };
}

/** What each bill starting in the window has that no message explains, on its contract only (reports/mod.rs `unexplained_parts`). */
function unexplainedBills(db: Db, me: Member, filter: Tags, w: { from: string; to: string }, by: string | null) {
  const parts = db.bills.flatMap((b) => {
    const check = reconciliationOf(db, b);
    const nanos = check ? parseDec(check.unexplained) : 0;
    return nanos > 0 ? [{ on: b.from, tags: { contract: b.contract }, nanos }] : [];
  });
  return besideCost(me, db, parts, filter, w, by);
}

/** Parts beside a report's cost, grouped like its rows, or no rows when the grouping holds none. */
function besideCost(me: Member, db: Db, all: { on: string; tags: Tags; nanos: number }[], filter: Tags, w: { from: string; to: string }, by: string | null) {
  const parts = all.filter((p) => p.on >= w.from && p.on <= w.to && contains(p.tags, filter) && canSee(db, me, p.tags));
  const total = parts.reduce((sum, p) => sum + p.nanos, 0);
  if (by && ["label", "agent_harness", "agent_name", "model", "day"].includes(by)) return { rows: null, total };
  const rows = new Map<string | null, number>();
  for (const p of parts) {
    const key = by ? (p.tags[by] ?? null) : null;
    rows.set(key, (rows.get(key) ?? 0) + p.nanos);
  }
  return { rows, total };
}

/**
 * What plans' fees pay of each line's cost (reports/plan_usage.rs): a line
 * on a flat contract whose bill starts in the window, less its part of the
 * bill's extra usage. Zero for every other line.
 */
function paidByFees(db: Db, w: { from: string; to: string }) {
  // Mirrors core `FeePays`: a provisioned model's message the bill names is paid whole; the others carry their part of what the bill charged as usage.
  const all = lines(db);
  const bills = db.bills.flatMap((b) => {
    if (b.from < w.from || b.from > w.to) return [];
    const check = reconciliationOf(db, b);
    if (!check || check.fee === null || check.covered === null) return [];
    const models = new Set(check.contract_kind === "flat" ? [] : (b.fee_models ?? []).map((name) => name.trim().toLowerCase()).filter(Boolean));
    const own = all.filter((l) => l.contract?.key === b.contract && l.day >= b.from && l.day <= b.to);
    const messages = parseDec(check.messages);
    const others = messages - costOf(own.filter((l) => models.has(l.message.model.toLowerCase())));
    const charged = messages - parseDec(check.covered);
    return [{ contract: b.contract, from: b.from, to: b.to, models, keep: others ? charged / others : 0 }];
  });
  return (l: ReturnType<typeof lines>[number]) => {
    const bill = bills.find((b) => l.contract?.key === b.contract && l.day >= b.from && l.day <= b.to);
    if (!bill) return 0;
    const cost = costOf([l]);
    if (bill.models.has(l.message.model.toLowerCase())) return cost;
    return Math.round(cost - cost * bill.keep);
  };
}

/** On a plan, metered and no contract: the cost report's parts by contract kind. */
function contractParts(db: Db, ls: ReturnType<typeof lines>, total: number, share: boolean) {
  const kindOf = (l: (typeof ls)[number]) => (l.contract ? (db.contracts.find((c) => c.key === l.contract?.key)?.kind ?? "metered") : null);
  const part = (nanos: number) => (share ? (total ? (nanos / total).toFixed(6) : "0") : dec(nanos));
  return {
    on_a_plan: part(costOf(ls.filter((l) => kindOf(l) === "flat"))),
    metered: part(costOf(ls.filter((l) => kindOf(l) === "metered"))),
    no_contract: part(costOf(ls.filter((l) => kindOf(l) === null))),
  };
}

/** A value of `contract`: its terms are required the first time, kept after. */
function addContract(db: Db, body: { key: string; title?: string | null; contract?: { provider: string; kind: string; fee?: string | null; fee_shares?: { by: string; percents: Record<string, number>; unassigned?: number } | null; fee_follows_all_usage?: boolean } | null }) {
  const key = body.key.trim();
  if (!key || /\s/.test(key)) return error(400, "bad_request", "Give the contract a key without spaces, such as anthropic-api.");
  const earlier = db.contracts.find((c) => c.key === key);
  const terms = body.contract;
  if (!terms && !earlier) return error(400, "bad_request", "contract: give its provider and kind");
  if (terms && terms.kind !== "metered" && terms.kind !== "flat") return error(400, "bad_request", "contract: kind is metered or flat");
  if (terms?.kind === "metered" && terms.fee) return error(400, "bad_request", "contract: only a flat contract has a fee");
  if (terms?.fee && !/^\d+(\.\d+)?$/.test(terms.fee)) return error(400, "bad_request", "contract: the fee is a decimal number, such as 200.00");
  if (terms && !terms.provider.trim()) return error(400, "bad_request", "contract: give its provider");
  const shares = terms?.fee_shares ? { ...terms.fee_shares, unassigned: terms.fee_shares.unassigned ?? 0 } : null;
  if (shares) {
    if (terms?.kind !== "flat") return error(400, "bad_request", "only a flat contract's fee has shares");
    for (const [key, percent] of Object.entries(shares.percents)) {
      if (!db.tagValues.some((t) => t.name === shares.by && t.key === key) && !db.attributeValues.some((a) => a.name === shares.by && a.key === key)) return error(400, "bad_request", `${shares.by}: ${key} is not a value on record; add it first`);
      if (!percent) return error(400, "bad_request", `${shares.by}: ${key} has no share; leave it out`);
    }
    if (Object.values(shares.percents).reduce((sum, p) => sum + p, shares.unassigned) !== 100) return error(400, "bad_request", "fixed shares of a fee add up to 100");
  }
  if (terms?.fee_follows_all_usage) {
    if (terms.kind !== "flat") return error(400, "bad_request", "only a flat contract's fee follows all usage");
    if (shares) return error(400, "bad_request", "a fee follows all usage or has fixed shares, not both");
  }
  const contract = {
    key,
    title: body.title?.trim() || earlier?.title || null,
    provider: terms?.provider.trim() ?? earlier?.provider ?? "",
    kind: (terms?.kind ?? earlier?.kind ?? "metered") as "metered" | "flat",
    fee: terms ? (terms.fee ? parseDec(terms.fee) : null) : (earlier?.fee ?? null),
    fee_shares: terms ? shares : (earlier?.fee_shares ?? null),
    fee_follows_all_usage: terms ? (terms.fee_follows_all_usage ?? false) : (earlier?.fee_follows_all_usage ?? false),
    // A name keeps a sign-in's contract its own; only a bill for it changes that.
    ...(earlier?.signed_in ? { signed_in: true } : {}),
  };
  db.contracts = [...db.contracts.filter((c) => c.key !== key), contract];
  const value = { id: nextId(db, "val"), name: "contract", key, title: contract.title, description: null, source_id: null, source_status: null, defaults: {}, recorded_at: now() };
  const view = contractView(contract);
  return HttpResponse.json({ ...valueView(value), contract: { provider: view.provider, kind: view.kind, fee: view.fee, fee_shares: view.fee_shares, fee_follows_all_usage: view.fee_follows_all_usage } }, { status: 201 });
}

function estimateView(db: Db, e: MockEstimate) {
  const accepted = acceptedFor(db, e.tags)?.id === e.id;
  const cost = costOf(lines(db).filter((l) => l.day >= e.from && l.day <= e.to && contains(l.tags, e.tags)));
  const hasCost = cost > 0;
  return {
    id: e.id,
    work: e.work,
    tags: e.tags as Record<string, never>,
    amount: dec(e.median),
    median: dec(e.median),
    markup_percent: e.markup_percent,
    distribution: e.bands,
    estimator: e.estimator,
    from: e.from,
    to: e.to,
    currency: "USD",
    recorded_at: e.recorded_at,
    accepted,
    cost: hasCost ? dec(cost) : null,
    deviation: accepted && hasCost ? dec(e.median - cost) : null,
    deviation_label: accepted && hasCost ? e.label : null,
  };
}

// Mirrors the core's reconcile (crates/core/src/state.rs, bill.rs): the
// messages under the bill's contract in its range, and beside the check the
// same provider's messages with no contract and the part from the fallback.
/**
 * The reference rates the mock knows, in US dollars per unit, the same on
 * every day. The service checks a bill in US dollars, so a bill in another
 * currency has no check until its rate is known (bills/mod.rs `reconcile`).
 */
const usdPer: Record<string, number> = { USD: 1, EUR: 1.25, GBP: 1.35, CHF: 1.2 };

function reconciliationOf(db: Db, original: Db["bills"][number]) {
  const rate = usdPer[original.currency];
  if (rate === undefined) return null;
  const convert = (nanos: number) => Math.round(nanos * rate);
  const b = { ...original, amount: convert(original.amount), fee: original.fee === null ? null : convert(original.fee), extra_usage: original.extra_usage === null ? null : convert(original.extra_usage) };
  const terms = db.contracts.find((c) => c.key === b.contract);
  const provider = terms?.provider ?? b.provider;
  const kind = terms?.kind ?? b.kind;
  // A metered bill with a fee of its own, such as a cloud's provisioned
  // throughput, is fee plus on-demand usage and stays metered.
  const provisioned = kind === "metered" && b.fee !== null;
  const ls = lines(db).filter((l) => l.day >= b.from && l.day <= b.to);
  const own = ls.filter((l) => l.contract?.key === b.contract);
  const messages = costOf(own);
  const fallback = costOf(own.filter((l) => l.contract?.by === "fallback"));
  const noContract = costOf(ls.filter((l) => !l.contract && l.message.provider === provider));
  const ids = new Set<string>();
  const unknown = new Set<string>();
  // Messages counted once each, priced or not (bills/mod.rs `message_counts`).
  const counted = new Set<string>();
  const notPriced = new Set<string>();
  for (const l of own) {
    const key = `${l.session.session_id}/${l.message.message_id}`;
    counted.add(key);
    if (l.costLabel === "not_priced_yet") notPriced.add(key);
    if (l.costLabel === "count_error") ids.add(l.message.message_id);
    if (l.costLabel === "not_priced_yet") unknown.add(`${l.message.provider}/${l.message.model}`);
  }
  let fee: number | null = null;
  let extra: number | null = null;
  let unexplained = b.amount - messages;
  let covered: number | null = null;
  if (kind === "flat") {
    fee = b.fee ?? (b.extra_usage !== null ? b.amount - b.extra_usage : (terms?.fee ?? null));
    extra = b.extra_usage ?? (fee !== null ? b.amount - fee : null);
    unexplained = fee !== null && extra !== null ? b.amount - fee - extra : 0;
    covered = extra !== null ? messages - extra : null;
  } else if (provisioned && b.fee !== null) {
    fee = b.fee;
    extra = b.extra_usage ?? b.amount - fee;
    // Messages of the provisioned models the bill names ran on the capacity: covered, never on demand (core `Reconciliation::provisioned`).
    const models = new Set((original.fee_models ?? []).map((name) => name.trim().toLowerCase()).filter(Boolean));
    const onModels = costOf(own.filter((l) => models.has(l.message.model.toLowerCase())));
    const beyond = messages - onModels - extra;
    covered = onModels + Math.max(beyond, 0);
    unexplained = b.amount - fee - extra + Math.max(-beyond, 0);
  }
  // What reports spread a fee over when it follows usage (core `fee_base`):
  // a provisioned fee only the messages of the models the bill names.
  const named = new Set((original.fee_models ?? []).map((name) => name.toLowerCase()));
  const feeBase = provisioned
    ? costOf(own.filter((l) => named.has(l.message.model.toLowerCase())))
    : kind !== "flat" || terms?.fee_shares ? null : terms?.fee_follows_all_usage ? costOf(ls) : messages;
  // The named models' messages with no contract, which the fee cannot reach (core `fee_models_without_contract`).
  const withoutContract = new Map<string, { model: string; keys: Set<string>; notPriced: Set<string>; cost: number }>();
  if (provisioned) {
    for (const l of ls.filter((l) => !l.contract && named.has(l.message.model.toLowerCase()))) {
      const found = withoutContract.get(l.message.model.toLowerCase()) ?? { model: l.message.model, keys: new Set<string>(), notPriced: new Set<string>(), cost: 0 };
      found.keys.add(`${l.session.session_id}/${l.message.message_id}`);
      if (l.costLabel !== "priced") found.notPriced.add(`${l.session.session_id}/${l.message.message_id}`);
      found.cost += l.nanos ?? 0;
      withoutContract.set(l.message.model.toLowerCase(), found);
    }
  }
  // Shown in the reporting currency at the same rates (bills/mod.rs `reconcile`).
  const reporting = db.organization.reporting_currency;
  const shownRate = usdPer[reporting] ?? 1;
  const out = (nanos: number) => dec(Math.round(nanos / shownRate));
  return {
    contract: b.contract,
    contract_kind: kind,
    bill: out(b.amount),
    messages: out(messages),
    unexplained: out(unexplained),
    fee: fee === null ? null : out(fee),
    extra_usage: extra === null ? null : out(extra),
    covered: covered === null ? null : out(covered),
    same_provider_no_contract: out(noContract),
    contract_from_fallback: out(fallback),
    a_message_is_wrong: kind === "flat" ? covered !== null && covered < 0 : unexplained < 0,
    count_errors: ids.size,
    not_priced_models: [...unknown],
    message_count: counted.size,
    not_priced_messages: notPriced.size,
    fee_base: feeBase === null ? null : out(feeBase),
    thin_base: fee !== null && feeBase !== null && thinBase(fee, feeBase),
    priced_models_no_contract: [],
    fee_models_no_contract: [...withoutContract.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([, found]) => ({ model: found.model, messages: found.keys.size, not_priced: found.notPriced.size, cost: out(found.cost) })),
    currency: usdPer[reporting] === undefined ? "USD" : reporting,
    invoiced: dec(original.amount),
    invoiced_currency: original.currency,
  };
}

function billView(db: Db, b: Db["bills"][number]) {
  return { ...b, fee_models: b.fee_models ?? [], contract_kind: b.kind, fee: b.fee === null ? null : dec(b.fee), extra_usage: b.extra_usage === null ? null : dec(b.extra_usage), amount: dec(b.amount), lines: [], exchange_rate: null, exchange_rate_given: false, reversed_by: null, reconciliation: reconciliationOf(db, b) };
}

/** The contract a bill goes to: the one it names, else its provider's only contract of its kind. */
function billContract(db: Db, provider: string, contract: string | null | undefined, kind: "metered" | "flat"): string {
  if (contract?.trim()) return contract.trim();
  const own = db.contracts.filter((c) => c.provider === provider && c.kind === kind);
  return own.length === 1 && own[0] ? own[0].key : `${provider}-${kind === "flat" ? "plan" : "api"}`;
}

/**
 * The contract and kind of each bill of a CSV file, as the bills area takes
 * them, or the first refusal (mirrors bill_uploads.rs `checked`): a file is
 * stored whole or not at all.
 */
function csvTerms(db: Db, bills: CsvBill[]): { contract: string; kind: "metered" | "flat" }[] | string {
  const out: { contract: string; kind: "metered" | "flat" }[] = [];
  for (const b of bills) {
    const refuse = (why: string) => `The ${b.provider} bill from ${b.from} to ${b.to}: ${why}.`;
    if (b.contract_kind !== null && b.contract_kind !== "metered" && b.contract_kind !== "flat") return refuse(`${JSON.stringify(b.contract_kind)} is not a contract kind: use metered or flat`);
    for (const part of [b.fee, b.extra_usage]) if (part !== null && part > b.amount) return refuse("the fee and the extra usage are in the bill's currency and not above its amount");
    const named = db.contracts.find((c) => c.key === b.contract);
    const kind = named?.kind ?? (b.contract_kind === "flat" ? "flat" : "metered");
    out.push({ contract: billContract(db, b.provider, b.contract, kind), kind });
  }
  return out;
}

/** A new contract a bill or a value names, added with its terms. */
function ensureContract(db: Db, key: string, provider: string, kind: "metered" | "flat", fee: number | null): void {
  if (!db.contracts.some((c) => c.key === key)) db.contracts.push({ key, title: null, provider, kind, fee });
}

function forecastPast(w: Window): Window[] {
  const n = days(w);
  const out: Window[] = [];
  let to = new Date(Date.parse(w.from) - 86_400_000);
  for (let i = 0; i < 3; i += 1) {
    const from = new Date(to.getTime() - (n - 1) * 86_400_000);
    out.unshift({ from: from.toISOString().slice(0, 10), to: to.toISOString().slice(0, 10) });
    to = new Date(from.getTime() - 86_400_000);
  }
  return out;
}

export const handlers = [
  // A build's own answers come first, so they win where they answer a path too.
  ...addedMocks({ API, member, fail: error, now }),

  // Sign-in, sign-up and the session
  http.post(`${API}/sign-in`, async ({ request }) => {
    const db = load();
    const { email } = (await request.json()) as { email: string };
    const person = db.people.find((p) => p.email.toLowerCase() === email.trim().toLowerCase() && p.status !== "removed");
    const token = person ? `link_${person.id}` : `signup_${crypto.randomUUID()}`;
    db.pendingLink = person ? { token, email: person.email } : { token, email: email.trim().toLowerCase(), url: `/signup?token=${token}` };
    save(db);
    return HttpResponse.json({ poll_token: null }, { status: 202 });
  }),
  http.post(`${API}/sign-up`, async ({ request }) => {
    const body = (await request.json()) as SignUpRequest;
    if (!body.organization_name.trim()) return error(400, "bad_request", "Give the organization a name.");
    save(organizationOf(createDb(), body.email.trim(), body));
    return HttpResponse.json({ poll_token: null }, { status: 202 });
  }),
  http.get(`${API}/sign-up/link`, ({ request }) => {
    const token = new URL(request.url).searchParams.get("token");
    const link = load().pendingLink;
    if (!link?.url || link.token !== token) return error(410, "gone", "This link no longer works: it was used, or it is older than 15 minutes.");
    return HttpResponse.json({ email: link.email });
  }),
  http.post(`${API}/sign-up/link`, async ({ request }) => {
    const body = (await request.json()) as SignUpWithLink;
    const link = load().pendingLink;
    if (!link?.url || link.token !== body.token) return error(410, "gone", "This link no longer works: it was used, or it is older than 15 minutes.");
    if (!body.organization_name.trim()) return error(400, "bad_request", "Give the organization a name.");
    const db = organizationOf(createDb(), link.email, body);
    const founder = db.people[0];
    if (founder) Object.assign(founder, { status: "joined", joined_at: now() });
    db.session = founder?.id ?? null;
    db.pendingLink = null;
    save(db);
    return new HttpResponse(null, { status: 204 });
  }),
  http.post(`${API}/sign-in/link`, async ({ request }) => {
    const db = load();
    const token = new URLSearchParams(await request.text()).get("token") ?? "";
    const person = db.people.find((p) => `link_${p.id}` === token);
    if (!person) return new HttpResponse("This sign-in link has expired. Ask for a new one.", { status: 410, headers: { "content-type": "text/html" } });
    const start = db.pendingLink?.start ?? "/";
    db.session = person.id;
    db.pendingLink = null;
    if (person.status === "invited") Object.assign(person, { status: "joined", joined_at: now() });
    save(db);
    return new HttpResponse(null, { status: 303, headers: { location: start } });
  }),
  http.post(`${API}/sign-out`, () => {
    const db = load();
    db.session = null;
    save(db);
    return new HttpResponse(null, { status: 204 });
  }),
  http.get(`${API}/invites/:code`, ({ params }) => {
    const db = load();
    const invite = db.invites.find((i) => i.code === params.code);
    const person = db.people.find((p) => p.id === invite?.person && p.status === "invited");
    if (!person) return error(404, "not_found", "This invite link does not work any more. Ask for a new one.");
    return HttpResponse.json({ email: person.email, organization_name: db.organization.name, no_mail_server: db.noMailServer ?? false });
  }),
  http.get(`${API}/health`, () => HttpResponse.json({ status: "ok", database: "ok", version: "1.0.0", edition: mockEdition() })),
  http.get(`${API}/__mock/last-link`, () => HttpResponse.json(load().pendingLink)),
  http.post(`${API}/__mock/reset`, () => {
    resetMockDb();
    return new HttpResponse(null, { status: 204 });
  }),
  http.get(`${API}/me`, member(({ db, me }) => HttpResponse.json({ credential: "session", person: me, organization: { id: db.organization.id, name: db.organization.name, slug: db.organization.slug }, org_manager_notice: null, mail_server: !db.noMailServer }))),

  // The organization
  // Mirrors organizations::sends_telemetry: an organization token in force, or telemetry arrived.
  http.get(`${API}/organization`, member(({ db }) => HttpResponse.json({ ...db.organization, sends_telemetry: db.organization.sends_telemetry || db.tokens.some((t) => t.kind === "organization"), cutoff: db.cutoff.cutoff }))),
  http.patch(
    `${API}/organization`,
    member(async ({ db, request }) => {
      const change = (await request.json()) as Record<string, unknown>;
      for (const [key, value] of Object.entries(change)) {
        if (value !== null && ["name", "approval", "reporting_currency", "sign_in_domains"].includes(key)) Object.assign(db.organization, { [key]: value });
      }
      return HttpResponse.json({ ...db.organization, cutoff: db.cutoff.cutoff });
    }, "org_manager"),
  ),

  // People, attributes and grants
  http.get(`${API}/members`, member(({ db }) => HttpResponse.json(db.people.filter((p) => p.status !== "removed")))),
  http.get(`${API}/organization/member-limit`, member(({ db }) => HttpResponse.json({ members: db.people.filter((p) => p.status !== "removed").length, member_limit: null, message: null }))),
  http.post(
    `${API}/members`,
    member(async ({ db, request }) => {
      const body = (await request.json()) as { email: string; name?: string; role?: Role; attributes?: Tags; setup?: string };
      if (db.people.some((p) => p.email.toLowerCase() === body.email.toLowerCase() && p.status !== "removed")) return error(409, "conflict", "Someone with this email is already a member.");
      const person: Member = {
        id: `p0000000-0000-4000-8000-${String(db.nextId++).padStart(12, "0")}`,
        name: body.name?.trim() || (body.email.split("@")[0] ?? body.email),
        email: body.email,
        role: body.role ?? "agent_manager",
        attributes: (body.attributes ?? {}),
        filters: [],
        other_ids: [],
        status: "invited",
        invited_at: now(),
        invite_sent_at: db.noMailServer ? null : now(),
        invite_link_shown_at: db.noMailServer ? now() : null,
        joined_at: null,
      };
      db.people.push(person);
      const code = `${db.organization.slug}-${String(db.nextId++).slice(-4)}`;
      db.invites.push({ code, person: person.id });
      return HttpResponse.json({ member: person, invite_url: `${new URL(request.url).origin}/i/${code}`, no_mail_server: db.noMailServer ?? false }, { status: 201 });
    }, "people_manager"),
  ),
  http.get(`${API}/telemetry-people`, member(({ db }) => HttpResponse.json(db.telemetryPeople), "org_manager")),
  // Mirrors POST /telemetry-people/this-is: the org manager's choice moves
  // every message with the id, also to someone with a token of their own,
  // and saves the id on them when nobody has it.
  http.post(`${API}/telemetry-people/this-is`, member(async ({ db, request }) => {
    const body = (await request.json()) as { attribute: string; id: string; person_id: string };
    const person = db.people.find((p) => p.id === body.person_id && p.status !== "removed");
    if (!person) return error(404, "not_found", "Not found.");
    const id = body.id.trim().toLowerCase();
    const holder = db.people.find((p) => p.email === id || p.other_ids.includes(id));
    if (!holder) person.other_ids = [...person.other_ids, id].sort();
    const t = db.telemetryPeople;
    const rows = t.no_person.filter((u) => u.attribute === body.attribute && u.id.toLowerCase() === id);
    const moved = rows.reduce((sum, u) => sum + u.messages, 0);
    t.no_person = t.no_person.filter((u) => !rows.includes(u));
    t.no_person_messages -= moved;
    t.no_person_claims_refused -= rows.filter((u) => u.claims_token_holder).reduce((sum, u) => sum + u.messages, 0);
    t.no_person_not_priced -= rows.reduce((sum, u) => sum + u.not_priced, 0);
    t.no_person_cost = (Number(t.no_person_cost) - rows.reduce((sum, u) => sum + Number(u.cost), 0)).toFixed(2);
    for (const u of rows) t.claimed.push({ person: person.email, attribute: u.attribute, id: u.id, through_gateway: false, messages: u.messages, hosts: u.hosts });
    save(db);
    return HttpResponse.json({ person: person.email, moved, before_cutoff: 0, id_saved: !holder || holder.id === person.id });
  }, "org_manager")),
  // Mirrors POST /members/import: a header row with email and any of name,
  // role, other_ids and attribute names; nothing is written while a row has
  // an error.
  http.post(`${API}/members/import`, member(async ({ db, request }) => {
    const body = (await request.json()) as { csv: string; preview?: boolean; send_invites?: boolean; columns?: Record<string, string> };
    const sendInvites = body.send_invites ?? true;
    const lines = body.csv.replace(/^\uFEFF/, "").split(/\r?\n/);
    const separator = (lines[0] ?? "").split(";").length > (lines[0] ?? "").split(",").length ? ";" : ",";
    // A directory's export (Google Workspace's "Email Address [Required]",
    // Entra's "mail") reads by its own column names; columns that are no
    // attribute name are left out instead of refused, and so are accounts
    // the directory says are suspended, archived or disabled.
    let exported = false;
    const headers = (lines[0] ?? "").split(separator).map((raw) => {
      let h = raw.trim().toLowerCase();
      const note = /^(.*?)\s*\[[^\]]*\]$/.exec(h);
      if (note) { exported = true; h = note[1] ?? h; }
      if (["email address", "e-mail", "mail", "primary email", "work email", "email_address"].includes(h)) { exported = true; return "email"; }
      if (["display name", "displayname", "full name"].includes(h)) return "name";
      if (["given name", "givenname", "firstname"].includes(h)) return "first name";
      if (["surname", "family name", "lastname"].includes(h)) return "last name";
      return h;
    });
    if (!headers.includes("email") && headers.includes("userprincipalname")) { exported = true; headers[headers.indexOf("userprincipalname")] = "email"; }
    // Columns read as another attribute; an org unit path is read as its last part.
    const paths = new Set<string>();
    for (const [rawColumn, rawAttribute] of Object.entries(body.columns ?? {})) {
      const column = rawColumn.trim().toLowerCase();
      const attribute = rawAttribute.trim().toLowerCase();
      if (!attribute || attribute === column) continue;
      if (headers.includes(attribute)) return error(400, "bad_request", `The file has a column "${attribute}" already: read "${column}" as another attribute, or leave it out.`);
      const at = headers.indexOf(column);
      if (at < 0) return error(400, "bad_request", `The file has no column "${column}".`);
      headers[at] = attribute;
      if (column === "org unit path") paths.add(attribute);
    }
    const lastPart = (path: string) => path.trim().replace(/\/+$/, "").split("/").pop()?.trim() ?? "";
    // Values match those on record, and earlier rows', without regard to case.
    const byCase = new Map(db.attributeValues.map((v) => [`${v.name}\u0000${v.key.toLowerCase()}`, v.key]));
    if (!headers.includes("email")) return error(400, "bad_request", "The file needs an email column, such as: email,name,team. A directory's export works too, such as Google Workspace's user download (Email Address [Required]) or Microsoft Entra's (mail).");
    const isStatus = (h: string) => h === "accountenabled" || (exported && (h === "status" || h === "new status"));
    const candidates = headers.filter((h) => h && !["email", "name", "role", "other_ids", "other ids", "first name", "last name", "userprincipalname"].includes(h) && !isStatus(h));
    const unknown = candidates.find((c) => !db.attributeNames.some((n) => n.name === c));
    if (unknown && !exported) return error(400, "bad_request", `The column "${unknown}" is no attribute name of the organization. Add it under Attributes, or leave the column out.`);
    const columns = candidates.filter((c) => db.attributeNames.some((n) => n.name === c));
    const leftOut = candidates.filter((c) => !columns.includes(c));
    let inactive = 0;
    const newValues = new Set<string>();
    const seen = new Set<string>();
    const rows = lines.slice(1).map((line, i) => ({ line: i + 2, cells: Object.fromEntries(headers.map((h, j) => [h, (line.split(separator)[j] ?? "").trim()])) })).filter((r) => Object.values(r.cells).some((v) => v)).filter(({ cells }) => {
      const off = Object.entries(cells).some(([h, v]) => isStatus(h) && (h === "accountenabled" ? v.toLowerCase() === "false" : ["suspended", "archived"].includes(v.toLowerCase())));
      if (off) inactive += 1;
      return !off;
    }).map(({ line, cells }) => {
      const email = (cells.email || cells.userprincipalname || "").toLowerCase();
      const found = db.people.find((p) => p.email === email && p.status !== "removed");
      const attributes = Object.fromEntries(columns.map((c) => [c, paths.has(c) ? lastPart(cells[c] ?? "") : (cells[c] ?? "")] as const).filter(([, v]) => v).map(([c, v]) => {
        const keyed = `${c}\u0000${v.toLowerCase()}`;
        if (!byCase.has(keyed)) byCase.set(keyed, v);
        return [c, byCase.get(keyed) ?? v];
      }));
      for (const [name, key] of Object.entries(attributes)) if (!db.attributeValues.some((v) => v.name === name && v.key === key)) newValues.add(`${name}: ${key}`);
      const otherIds = [...new Set([...(found?.other_ids ?? []), ...(cells.other_ids ?? cells["other ids"] ?? "").split(/[\s,;]+/).map((id) => id.toLowerCase()).filter((id) => id && id !== email)])].sort();
      const role = (cells.role ?? "").toLowerCase().replace(/[_-]/g, " ");
      let problem: string | null = null;
      if (!/^[^@\s]+@[^@\s]+$/.test(email)) problem = email ? `"${email}" is no email address.` : "The email is missing.";
      else if (seen.has(email)) problem = `${email} is in the file twice.`;
      else if (role && role !== "agent manager" && role !== "org manager") problem = role === "people manager" ? "A people manager needs filters: import them as agent manager, then change the role under Grants and roles." : `"${role}" is no role: agent manager or org manager.`;
      const taken = otherIds.find((id) => db.people.some((p) => p.email !== email && (p.email === id || p.other_ids.includes(id))));
      if (!problem && taken) problem = `${taken} already names another member.`;
      seen.add(email);
      const name = cells.name || [cells["first name"], cells["last name"]].filter(Boolean).join(" ") || found?.name || "";
      const changes = found ? found.name !== name || found.other_ids.join() !== otherIds.join() || Object.entries(attributes).some(([n, k]) => found.attributes[n] !== k) : true;
      return {
        line,
        email,
        name,
        role: found?.role ?? (role === "org manager" ? "org_manager" : "agent_manager"),
        attributes,
        other_ids: otherIds,
        outcome: problem ? "error" : !found ? "invite" : changes ? "update" : "unchanged",
        error: problem,
        // Messages on no person that carry the email or an other id move to
        // them, except a claim through the shared token on someone with a
        // token of their own, which stays.
        moves: problem ? 0 : db.telemetryPeople.no_person.filter((u) => !u.claims_token_holder && carries(u, [email, ...otherIds])).reduce((sum, u) => sum + u.messages, 0),
        stays: problem ? 0 : db.telemetryPeople.no_person.filter((u) => u.claims_token_holder === email).reduce((sum, u) => sum + u.messages, 0),
      } satisfies ImportRow;
    });
    if (!rows.length) return error(400, "bad_request", inactive ? "Every person in the file is suspended, archived or disabled in the directory." : "The file has a header and no people.");
    // Members in the file invited and never sent the invite: an import with invites sends theirs.
    const uninvited = db.people.filter((p) => p.status === "invited" && !p.invite_sent_at && !p.invite_link_shown_at && rows.some((r) => !r.error && r.email === p.email));
    const answer = { rows, uninvited: uninvited.length, invites_sent: 0, invited: rows.filter((r) => r.outcome === "invite").length, updated: rows.filter((r) => r.outcome === "update").length, errors: rows.filter((r) => r.outcome === "error").length, moves: rows.reduce((sum, r) => sum + r.moves, 0), stay_claimed: rows.reduce((sum, r) => sum + r.stays, 0), stay_before_cutoff: 0, left_out_columns: leftOut, inactive, new_values: [...newValues].sort(), imported: false };
    if (body.preview) return HttpResponse.json(answer);
    const first = rows.find((r) => r.error);
    if (first) return error(400, "bad_request", `Line ${String(first.line)}: ${first.error ?? ""} Nothing was imported; fix the file and try again.`);
    for (const v of newValues) {
      const [name = "", key = ""] = v.split(": ");
      db.attributeValues.push({ id: nextId(db, "val"), name, key, title: null, description: null, source_id: null, source_status: null, defaults: {}, recorded_at: now() });
    }
    for (const r of rows) {
      const found = db.people.find((p) => p.email === r.email && p.status !== "removed");
      if (found) {
        Object.assign(found, { name: r.name, other_ids: r.other_ids, attributes: { ...found.attributes, ...r.attributes } });
      } else {
        const person: Member = { id: `p0000000-0000-4000-8000-${String(db.nextId++).padStart(12, "0")}`, name: r.name || (r.email.split("@")[0] ?? r.email), email: r.email, role: r.role, attributes: r.attributes, filters: [], other_ids: r.other_ids, status: "invited", invited_at: now(), invite_sent_at: sendInvites ? now() : null, invite_link_shown_at: null, joined_at: null };
        db.people.push(person);
        db.invites.push({ code: `${db.organization.slug}-${String(db.nextId++).slice(-4)}`, person: person.id });
      }
    }
    if (sendInvites) for (const p of uninvited) p.invite_sent_at = now();
    return HttpResponse.json({ ...answer, invites_sent: sendInvites ? answer.invited + uninvited.length : 0, imported: true });
  }, "org_manager")),
  http.patch(
    `${API}/members/:id`,
    member(async ({ db, params, request }) => {
      const person = db.people.find((p) => p.id === params.id);
      if (!person) return error(404, "not_found", "No such member.");
      const change = (await request.json()) as { name?: string | null; role?: Role | null; filters?: Tags[] | null; other_ids?: string[] | null };
      const managers = db.people.filter((p) => p.role === "org_manager" && p.status !== "removed");
      if (change.role && change.role !== "org_manager" && person.role === "org_manager" && managers.length === 1) return error(409, "conflict", "The last org manager cannot change role. Make someone else an org manager first.");
      if (change.role === "people_manager" && !(change.filters ?? person.filters).length) return error(400, "bad_request", "A people manager needs at least one filter, such as team: web or client: acme.");
      if (change.name) person.name = change.name;
      if (change.role) person.role = change.role;
      if (change.filters) person.filters = change.filters;
      if (change.other_ids) {
        const others = [...new Set(change.other_ids.map((id) => id.trim().toLowerCase()).filter((id) => id && id !== person.email))].sort();
        if (others.some((id) => /\s/.test(id))) return error(400, "bad_request", "An other id has no spaces.");
        const taken = others.find((id) => db.people.some((p) => p.id !== person.id && (p.email === id || p.other_ids.includes(id))));
        if (taken) return error(409, "conflict", `${taken} already names another member.`);
        person.other_ids = others;
        // Telemetry that waited on no person under one of these ids moves to them.
        const t = db.telemetryPeople;
        for (const moved of t.no_person.filter((u) => carries(u, others))) {
          t.no_person_messages -= moved.messages;
          t.no_person_cost = (Number(t.no_person_cost) - Number(moved.cost)).toFixed(2);
          t.claimed.push({ person: person.email, attribute: moved.attribute, id: moved.id, through_gateway: false, messages: moved.messages, hosts: moved.hosts });
        }
        t.no_person = t.no_person.filter((u) => !carries(u, others));
      }
      if (person.role !== "people_manager") person.filters = [];
      return HttpResponse.json(person);
    }, "org_manager"),
  ),
  http.post(`${API}/members/:id/invite`, member(({ db, params, request }) => {
    const person = db.people.find((p) => p.id === params.id);
    if (!person) return error(404, "not_found", "No such member.");
    const code = db.invites.find((i) => i.person === person.id)?.code ?? "kestrel-0000";
    // Without a mail server the link is shown instead, and counts as invited (members.rs `link_shown`).
    if (db.noMailServer) person.invite_link_shown_at = now();
    else person.invite_sent_at = now();
    return HttpResponse.json({ member: person, invite_url: `${new URL(request.url).origin}/i/${code}`, no_mail_server: db.noMailServer ?? false });
  }, "people_manager")),
  // Mirrors POST /members/invites: everyone invited and never sent the invite gets it.
  http.post(`${API}/members/invites`, member(({ db }) => {
    const due = db.people.filter((p) => p.status === "invited" && !p.invite_sent_at && !p.invite_link_shown_at);
    if (db.noMailServer) return HttpResponse.json({ sent: 0, not_sent: due.length, no_mail_server: true });
    for (const p of due) p.invite_sent_at = now();
    return HttpResponse.json({ sent: due.length, not_sent: 0, no_mail_server: false });
  }, "org_manager")),
  http.delete(`${API}/members/:id`, member(({ db, params, me }) => {
    const person = db.people.find((p) => p.id === params.id);
    if (!person) return error(404, "not_found", "No such member.");
    if (person.id === me.id) return error(409, "conflict", "You cannot remove yourself.");
    person.status = "removed";
    return new HttpResponse(null, { status: 204 });
  }, "org_manager")),
  http.get(`${API}/attributes`, member(({ db }) => HttpResponse.json(db.attributeNames.map((n) => ({ ...n, values: db.attributeValues.filter((v) => v.name === n.name).map(valueView) }))))),
  http.post(`${API}/attributes`, member(async ({ db, request }) => {
    const { name } = (await request.json()) as { name: string };
    if (!/^[a-z][a-z0-9_-]*$/.test(name)) return error(400, "bad_request", "An attribute name is lowercase letters, digits, - and _.");
    if (db.attributeNames.some((n) => n.name === name)) return new HttpResponse(null, { status: 200 });
    db.attributeNames.push({ name, built_in: false });
    return new HttpResponse(null, { status: 201 });
  }, "org_manager")),
  http.post(`${API}/attributes/:name/values`, member(async ({ db, me, params, request }) => {
    const body = (await request.json()) as { key: string; title?: string | null; defaults?: Tags | null };
    if (!db.attributeNames.some((n) => n.name === params.name)) return error(404, "not_found", `There is no attribute name ${params.name ?? ""}.`);
    if (!body.key.trim()) return error(400, "bad_request", "Give the value a key.");
    const v: MockValue = { id: nextId(db, "val"), name: params.name ?? "", key: body.key.trim(), title: body.title ?? null, description: null, source_id: null, source_status: null, defaults: body.defaults ?? {}, recorded_at: now() };
    db.attributeValues = [...db.attributeValues.filter((x) => !(x.name === v.name && x.key === v.key)), v];
    record(db, "attribute value", { name: v.name, key: v.key }, me.email, v.id);
    return HttpResponse.json(valueView(v), { status: 201 });
  }, "people_manager")),
  http.post(`${API}/people/:id/attributes`, member(async ({ db, me, params, request }) => {
    const body = (await request.json()) as { name: string; key: string; from?: string | null };
    const person = db.people.find((p) => p.id === params.id);
    if (!person) return error(404, "not_found", "No such member.");
    if (!db.attributeValues.some((v) => v.name === body.name && v.key === body.key)) return error(400, "bad_request", `${body.name}: ${body.key} is not an attribute value yet. Add it first.`);
    person.attributes = { ...(person.attributes), [body.name]: body.key };
    const view = { id: nextId(db, "pat"), person: person.id, name: body.name, key: body.key, from: body.from ?? null };
    db.personAttributes.push(view);
    record(db, "attribute", view, me.email, view.id);
    return HttpResponse.json(view, { status: 201 });
  }, "people_manager")),
  http.get(`${API}/grants`, member(({ db, me }) => {
    const fromRoles = db.people
      .filter((p) => p.status !== "removed")
      .flatMap((p) => {
        const self = { person: p.email };
        const grants: { capability: string; filter: Tags }[] = [{ capability: "record", filter: {} }, { capability: "view", filter: self }];
        if (p.role === "people_manager") for (const f of p.filters as unknown as Tags[]) for (const c of ["view", "assign", "approve", "plan", "grant"]) grants.push({ capability: c, filter: f });
        if (p.role === "org_manager") for (const c of ["view", "assign", "approve", "plan", "grant", "adjust"]) grants.push({ capability: c, filter: {} });
        return grants.map((g, i) => ({ id: `role_${p.id}_${String(i)}`, person: p.email, capability: g.capability, filter: g.filter as Record<string, never>, from_role: true, recorded_at: p.invited_at }));
      });
    const all = [...fromRoles, ...db.grants];
    return HttpResponse.json(me.role === "org_manager" ? all : all.filter((g) => g.person === me.email || (me.role === "people_manager" && me.filters.some((f) => contains(g.filter, f)))));
  })),
  http.post(`${API}/grants`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { person: string; capability: string; filter?: Tags };
    if (!["view", "assign", "approve", "plan", "grant"].includes(body.capability)) return error(400, "bad_request", "The capability is one of view, assign, approve, plan or grant.");
    if (!db.people.some((p) => p.email === body.person)) return error(400, "bad_request", `${body.person} is not a member.`);
    const filter = body.filter ?? {};
    if (me.role !== "org_manager" && !me.filters.some((f) => contains(filter, f))) return error(403, "forbidden", "You can grant only inside your own filters.");
    db.grants = db.grants.filter((g) => !(g.person === body.person && g.capability === body.capability));
    const grant = { id: nextId(db, "grt"), person: body.person, capability: body.capability, filter: filter as Record<string, never>, from_role: false, recorded_at: now() };
    db.grants.push(grant);
    record(db, "grant", grant, me.email, grant.id);
    return HttpResponse.json(grant, { status: 201 });
  }, "people_manager")),

  // Tags
  http.get(`${API}/tags`, member(({ db }) => HttpResponse.json(withContractName(db.tagNames).map((n) => ({ ...n, values: db.tagValues.filter((v) => v.name === n.name).map(valueView) }))))),
  http.post(`${API}/tags`, member(async ({ db, request }) => {
    const { name } = (await request.json()) as { name: string };
    if (!/^[a-z][a-z0-9_-]*$/.test(name)) return error(400, "bad_request", "A tag name is lowercase letters, digits, - and _.");
    if (["person", "team", "department", "location"].includes(name)) return error(400, "bad_request", `${name} is an attribute name, not a tag name.`);
    if (db.tagNames.some((n) => n.name === name)) return new HttpResponse(null, { status: 200 });
    db.tagNames.push({ name, built_in: false });
    return new HttpResponse(null, { status: 201 });
  }, "org_manager")),
  http.delete(`${API}/tags/:name`, member(({ db, params }) => {
    const found = db.tagNames.find((n) => n.name === params.name);
    if (!found) return error(404, "not_found", "No such tag name.");
    if (found.built_in) return error(409, "conflict", "The built-in tag names stay.");
    db.tagNames = db.tagNames.filter((n) => n !== found);
    return new HttpResponse(null, { status: 204 });
  }, "org_manager")),
  http.post(`${API}/tags/:name/values`, member(async ({ db, me, params, request }) => {
    const body = (await request.json()) as { key: string; title?: string | null; description?: string | null; defaults?: Tags | null; contract?: { provider: string; kind: string; fee?: string | null } | null };
    if (params.name === "contract") return addContract(db, body);
    if (body.contract) return error(400, "bad_request", "contract: terms go on a value of contract only");
    if (!db.tagNames.some((n) => n.name === params.name)) return error(404, "not_found", `There is no tag name ${params.name ?? ""}.`);
    if (!body.key.trim()) return error(400, "bad_request", "Give the value a key.");
    const v: MockValue = { id: nextId(db, "val"), name: params.name ?? "", key: body.key.trim(), title: body.title ?? null, description: body.description ?? null, source_id: null, source_status: null, defaults: body.defaults ?? {}, recorded_at: now() };
    db.tagValues = [...db.tagValues.filter((x) => !(x.name === v.name && x.key === v.key)), v];
    record(db, "tag value", { name: v.name, key: v.key }, me.email, v.id);
    return HttpResponse.json(valueView(v), { status: 201 });
  }, "people_manager")),

  // Sessions, messages, splits
  http.get(`${API}/sessions`, member(({ db, me, url }) => {
    const filter = filterFromText(url.searchParams.get("filter") ?? "");
    const from = url.searchParams.get("from") ?? "0000-00-00";
    const to = url.searchParams.get("to") ?? "9999-99-99";
    const one = url.searchParams.get("session_id");
    const unassigned = url.searchParams.get("unassigned") === "true";
    const sessions = db.sessions
      .filter((s) => !one || s.session_id === one)
      .filter((s) => s.started_at.slice(0, 10) >= from && s.started_at.slice(0, 10) <= to)
      .map((s) => ({ s, view: sessionView(db, s) }))
      .filter(({ view }) => view.parts.some((p) => canSee(db, me, p.tags) && contains(p.tags, filter)))
      .filter(({ view }) => !unassigned || view.assigned_by === "default")
      .sort((a, b) => b.s.started_at.localeCompare(a.s.started_at))
      .map(({ view }) => view);
    // shown_cost in the reporting currency at the bills' rates (sessions.rs, ADR 0048).
    const reporting = db.organization.reporting_currency;
    const rate = usdPer[reporting];
    const shown = rate === undefined ? sessions : sessions.map((v) => ({ ...v, shown_cost: dec(Math.round((Number(v.cost) * 1e9) / rate)) }));
    return HttpResponse.json({ as_of: now(), currency: "USD", shown_currency: rate === undefined ? "USD" : reporting, sessions: shown });
  })),
  http.get(`${API}/messages`, member(({ db, me, url }) => {
    const one = url.searchParams.get("session_id");
    const messages = db.sessions
      .filter((s) => !one || s.session_id === one)
      .flatMap((s) => {
        const split = splitOf(db, s);
        return s.messages.map((m) => {
          const cost = messageCost(db, m, contractOf(db, s, m)?.key ?? null);
          return {
            message_id: m.message_id,
            session_id: s.session_id,
            person: s.person,
            provider: m.provider,
            model: m.model,
            contract: contractOf(db, s, m)?.key ?? null,
            contract_by: contractOf(db, s, m)?.by ?? null,
            on_a_plan: db.contracts.find((c) => c.key === contractOf(db, s, m)?.key)?.kind === "flat",
            at: m.at,
            agent_harness: s.agent_harness,
            agent_name: s.agent_name,
            tokens: m.tokens,
            cost: cost.nanos === null ? null : dec(cost.nanos),
            cost_label: cost.label,
            reported_cost: null,
            facts: {},
            signals: {},
            assigned_by: split.by,
            submitted: submittedOf(db, s),
            parts: split.parts.map((p) => {
              const tags = fullTags(db, p.tags, s.person);
              return { fraction: String(p.bp / 10_000), assigned: p.tags as Record<string, never>, tags: tags as Record<string, never>, label: labelOf(tags), amount: dec(((cost.nanos ?? 0) * p.bp) / 10_000) };
            }),
          };
        });
      })
      .filter((m) => m.parts.some((p) => canSee(db, me, p.tags)));
    return HttpResponse.json({ as_of: now(), currency: "USD", messages });
  })),
  http.post(`${API}/splits`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { session_id: string; parts: { fraction?: string | null; tags?: Tags }[] };
    const s = db.sessions.find((x) => x.session_id === body.session_id);
    if (!s) return error(404, "not_found", "No such session.");
    if (!mayAssign(db, me, s)) return error(403, "forbidden", "You may split your own sessions, or others' inside a filter you hold assign on.");
    if (s.started_at.slice(0, 10) <= (db.cutoff.cutoff ?? "") && me.role !== "org_manager") return error(403, "forbidden", "This session is before the cutoff. Only an org manager with adjust may add events there.");
    if (!body.parts.length) return error(400, "bad_request", "A split has at least one part.");
    const bps = body.parts.map((p) => Math.round(Number(p.fraction ?? (body.parts.length === 1 ? "1" : "NaN")) * 10_000));
    if (bps.some((b) => !Number.isFinite(b) || b <= 0)) return error(400, "bad_request", "Each fraction is a number above 0.");
    if (bps.reduce((a, b) => a + b, 0) !== 10_000) return error(400, "bad_request", "The fractions of a split add up to 1.");
    for (const part of body.parts) {
      for (const [name, key] of Object.entries(part.tags ?? {})) {
        if (!db.tagNames.some((n) => n.name === name)) return error(400, "bad_request", `${name} is not a tag name.`);
        if (!db.tagValues.some((v) => v.name === name && v.key === key)) return error(400, "bad_request", `${name}: ${key} is not a tag value yet.`);
      }
    }
    const split = { id: nextId(db, "spl"), session_id: s.session_id, parts: body.parts.map((p, i) => ({ bp: bps[i] ?? 0, tags: p.tags ?? {} })), recorded_at: now(), by: me.email };
    const earlier = db.splits.filter((x) => x.session_id === s.session_id).at(-1);
    db.splits.push(split);
    record(db, "split", { session_id: s.session_id }, me.email, split.id);
    const view = sessionView(db, s);
    return HttpResponse.json({ id: split.id, session_id: s.session_id, message_id: null, parts: view.parts, recorded_at: split.recorded_at, supersedes: earlier?.id ?? null }, { status: 201 });
  })),

  // Submissions and approval
  http.get(`${API}/submissions`, member(({ db, me }) => {
    const mine = (p: string) => p === me.email;
    const inView = (p: string) => canSee(db, me, fullTags(db, {}, p));
    return HttpResponse.json(db.submissions.filter((s) => mine(s.person) || inView(s.person)).sort((a, b) => b.to.localeCompare(a.to)));
  })),
  http.post(`${API}/submissions`, member(({ db, me }) => {
    const last = db.submissions.filter((s) => s.person === me.email && s.status !== "rejected").map((s) => s.to).sort().at(-1);
    const rejected = db.submissions.filter((s) => s.person === me.email && s.status === "rejected");
    const from = rejected.map((s) => s.from).sort()[0] ?? (last ? new Date(Date.parse(last) + 86_400_000).toISOString().slice(0, 10) : "2026-01-01");
    db.submissions = db.submissions.filter((s) => !(s.person === me.email && s.status === "rejected"));
    const mineIn = db.sessions.filter((s) => s.person === me.email && s.started_at.slice(0, 10) >= from && s.started_at.slice(0, 10) <= TODAY);
    if (!mineIn.length) return error(400, "nothing_to_submit", "There is nothing to submit: no messages since your last submit.");
    const cost = mineIn.reduce((sum, s) => sum + s.messages.reduce((t, m) => t + (messageCost(db, m, contractOf(db, s, m)?.key ?? null).nanos ?? 0), 0), 0);
    const sub = { id: nextId(db, "sub"), person: me.email, from, to: TODAY, messages: mineIn.reduce((n, s) => n + s.messages.length, 0), cost: dec(cost), status: db.organization.approval ? "submitted" : "approved", reason: null };
    db.submissions.push(sub);
    record(db, "submit", sub, me.email, sub.id);
    return HttpResponse.json(sub, { status: 201 });
  })),
  http.post(`${API}/submissions/:id/approve`, member(({ db, me, params }) => {
    const sub = db.submissions.find((s) => s.id === params.id);
    if (!sub) return error(404, "not_found", "No such submission.");
    if (!db.organization.approval) return error(409, "conflict", "Approval is off in this organization.");
    if (sub.person === me.email) return error(403, "forbidden", "Nobody approves their own submission.");
    if (!canSee(db, me, fullTags(db, {}, sub.person))) return error(403, "forbidden", "You hold approve on no filter its messages are in.");
    sub.status = "approved";
    sub.reason = null;
    record(db, "approval", { submission: sub.id, approved: true }, me.email);
    return HttpResponse.json(sub);
  }, "people_manager")),
  http.post(`${API}/submissions/:id/reject`, member(async ({ db, me, params, request }) => {
    const sub = db.submissions.find((s) => s.id === params.id);
    if (!sub) return error(404, "not_found", "No such submission.");
    const { reason } = (await request.json()) as { reason: string };
    if (!reason.trim()) return error(400, "bad_request", "Give a reason, so they know what to fix.");
    if (sub.person === me.email) return error(403, "forbidden", "Nobody rejects their own submission.");
    sub.status = "rejected";
    sub.reason = reason.trim();
    record(db, "approval", { submission: sub.id, approved: false, reason }, me.email);
    return HttpResponse.json(sub);
  }, "people_manager")),
  http.get(`${API}/submit-requests`, member(({ db, me }) =>
    HttpResponse.json(db.submitRequests.map((r) => ({ ...r, done: db.submissions.some((s) => s.person === me.email && s.to >= r.until && s.status !== "rejected") }))),
  )),
  http.post(`${API}/submit-requests`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { until: string; message?: string | null };
    const req = { id: nextId(db, "req"), until: body.until, message: body.message ?? null, requested_at: now(), requested_by: me.email, done: false };
    db.submitRequests.push(req);
    return HttpResponse.json(req, { status: 201 });
  }, "org_manager")),

  // Reversals and the log
  http.post(`${API}/reversals`, member(async ({ db, me, request }) => {
    const { event_id } = (await request.json()) as { event_id: string };
    const before = JSON.stringify([db.rules, db.grants, db.prices, db.splits, db.saved, db.contractAssignments]);
    db.rules = db.rules.filter((r) => r.id !== event_id || (r.scope === "organization" && me.role !== "org_manager"));
    db.grants = db.grants.filter((g) => g.id !== event_id);
    db.prices = db.prices.filter((p) => p.id !== event_id || p.source === "managed");
    db.splits = db.splits.filter((s) => s.id !== event_id);
    db.saved = db.saved.filter((s) => s.id !== event_id);
    db.contractAssignments = db.contractAssignments.filter((a) => a.id !== event_id);
    if (before === JSON.stringify([db.rules, db.grants, db.prices, db.splits, db.saved, db.contractAssignments])) return error(404, "not_found", "There is no event with that id you may reverse.");
    const id = record(db, "reversal", { event_id }, me.email);
    return HttpResponse.json({ id, event_id }, { status: 201 });
  })),
  http.get(`${API}/events`, member(({ db, url }) => {
    const kind = url.searchParams.get("kind");
    const estimates = db.estimates.map((e) => ({ id: e.id, kind: "estimate", record: { kind: "estimate", description: e.work, tags: e.tags }, recorded_at: e.recorded_at, recorded_by: e.estimator === "classifier" ? null : e.estimator, supersedes: null }));
    return HttpResponse.json([...estimates, ...db.events].filter((e) => !kind || e.kind === kind));
  })),

  // Plans and estimates
  http.post(`${API}/estimates`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { work: string; tags?: Tags; median?: string | null; markup_percent?: number | null; from?: string | null; to?: string | null };
    if (!body.work.trim()) return error(400, "bad_request", "Describe the work.");
    const markup = body.markup_percent ?? 0;
    const from = body.from ?? TODAY;
    const to = body.to ?? new Date(Date.parse(from) + 29 * 86_400_000).toISOString().slice(0, 10);
    // The classifier's answer in the mocks: 140 for every 100 characters, at least 60.
    const base = body.median ? parseDec(body.median) : Math.max(60, Math.round(body.work.length * 1.4)) * 1e9;
    const median = Math.round((base * (100 + markup)) / 100);
    const m = median / 1e9;
    const bands = body.median ? [] : [
      { p: "0.25", up_to: (m * 0.7).toFixed(2) },
      { p: "0.50", up_to: (m * 1.3).toFixed(2) },
      { p: "0.25", up_to: null },
    ];
    const e: MockEstimate = { id: nextId(db, "est"), work: body.work.trim(), tags: body.tags ?? {}, median, markup_percent: markup, bands, estimator: body.median ? me.email : "classifier", from, to, recorded_at: now(), label: null };
    db.estimates.push(e);
    return HttpResponse.json(estimateView(db, e), { status: 201 });
  })),
  http.get(`${API}/estimates/:id`, member(({ db, params }) => {
    const e = db.estimates.find((x) => x.id === params.id);
    return e ? HttpResponse.json(estimateView(db, e)) : error(404, "not_found", "No such estimate.");
  })),
  http.post(`${API}/estimates/:id/accept`, member(({ db, me, params }) => {
    const e = db.estimates.find((x) => x.id === params.id);
    if (!e) return error(404, "not_found", "No such estimate.");
    if (!Object.keys(e.tags).length) return error(400, "bad_request", "Tag the estimate first: a plan is for a tag set.");
    db.accepted[filterKey(e.tags)] = e.id;
    const id = record(db, "accept", { estimate: e.id }, me.email);
    return HttpResponse.json({ id, estimate: estimateView(db, e) }, { status: 201 });
  }, "people_manager")),
  http.get(`${API}/shares`, member(({ db }) => {
    const sums = (project: string, day: string) => db.shares.filter((s) => s.project === project && s.from <= day && (!s.to || s.to >= day)).reduce((t, s) => t + Number(s.fraction), 0);
    return HttpResponse.json(db.shares.map((s) => {
      const total = sums(s.project, s.from);
      return { ...s, over: total > 1 ? String(Math.round(total * 100) / 100) : null };
    }));
  })),
  http.post(`${API}/shares`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { person: string; project: string; fraction: string; from: string; to?: string | null };
    const fraction = Number(body.fraction);
    if (!(fraction > 0 && fraction <= 1)) return error(400, "bad_request", "A share is a fraction above 0 and up to 1.");
    if (!db.tagValues.some((v) => v.name === "project" && v.key === body.project)) return error(400, "bad_request", `project: ${body.project} is not a tag value.`);
    if (!db.people.some((p) => p.email === body.person)) return error(400, "bad_request", `${body.person} is not a member.`);
    const share = { id: nextId(db, "shr"), person: body.person, project: body.project, fraction: String(fraction), from: body.from, to: body.to ?? null, over: null };
    db.shares.push(share);
    record(db, "share", share, me.email, share.id);
    return HttpResponse.json(share, { status: 201 });
  }, "people_manager")),

  // Cutoff
  http.get(`${API}/cutoff`, member(({ db }) => HttpResponse.json(db.cutoff))),
  http.post(`${API}/cutoff`, member(async ({ db, me, request }) => {
    const { cutoff } = (await request.json()) as { cutoff: string };
    if (!/^\d{4}-\d{2}-\d{2}$/.test(cutoff)) return error(400, "bad_request", "The cutoff is a day, YYYY-MM-DD.");
    if (cutoff > TODAY) return error(400, "bad_request", "The cutoff cannot be after today.");
    const id = record(db, "cutoff", { cutoff }, me.email);
    db.cutoff = { cutoff, event_id: id, frozen_as_of: `${cutoff}T00:00:00Z`, moved_at: now(), moved_by: me.email };
    db.organization.cutoff = cutoff;
    return HttpResponse.json(db.cutoff, { status: 201 });
  }, "org_manager")),

  // Price table
  http.get(`${API}/price-table`, member(({ db }) => HttpResponse.json({ as_of: now(), rows: db.prices }))),
  http.post(`${API}/price-table/rows`, member(async ({ db, request }) => {
    const body = (await request.json()) as { provider: string; model: string; kind: string; price_per_million: string; valid_from: string; contract?: string | null };
    const contract = body.contract?.trim() ? db.contracts.find((c) => c.key === body.contract?.trim()) : undefined;
    if (body.contract?.trim() && !contract) return error(400, "bad_request", `contract: ${body.contract} is not a contract on record`);
    if (contract && contract.provider !== body.provider.trim()) return error(400, "bad_request", `contract: ${contract.key} is a contract with ${contract.provider}, not ${body.provider}`);
    if (!/^[a-z][a-z0-9_]{0,63}$/.test(body.kind)) return error(400, "bad_request", `${JSON.stringify(body.kind)} is not a token kind: use up to 64 small letters, digits and _, starting with a letter`);
    if (!/^\d+(\.\d+)?$/.test(body.price_per_million)) return error(400, "bad_request", "The price per million is a decimal number, such as 15.00.");
    if (!body.provider.trim() || !body.model.trim()) return error(400, "bad_request", "Give the provider and the model.");
    if (!/^\d{4}-\d{2}-\d{2}$/.test(body.valid_from)) return error(400, "bad_request", "Valid from is a day, YYYY-MM-DD.");
    const row = { id: nextId(db, "prc"), ...body, contract: contract?.key ?? null, provider: body.provider.trim(), model: body.model.trim(), source: "organization", recorded_at: now() };
    db.prices.push(row);
    return HttpResponse.json(row, { status: 201 });
  }, "org_manager")),

  // A name a cloud gives a model, priced as a model the table has (docs:
  // Price table > Names a cloud gives a model): every price of the model, as
  // rows of the organization's own.
  http.post(`${API}/price-table/same-as`, member(async ({ db, request }) => {
    const body = (await request.json()) as { provider: string; model: string; same_as: string };
    const provider = body.provider.trim().toLowerCase();
    const model = body.model.trim();
    const sameAs = body.same_as.trim();
    if (!model || !sameAs) return error(400, "bad_request", "Give the name and the model it is priced as.");
    if (model === sameAs) return error(400, "bad_request", "model and same_as are the same name");
    const source = db.prices.filter((p) => p.provider === provider && p.model === sameAs && !p.contract && !p.attribute);
    if (!source.length) return error(400, "bad_request", `${provider}/${sameAs} has no prices; pick a model the price table has`);
    const fresh = source.filter((p) => !db.prices.some((q) => q.provider === provider && q.model === model && q.kind === p.kind && q.valid_from === p.valid_from && q.price_per_million === p.price_per_million));
    if (!fresh.length) return error(409, "conflict", `${model} already has the prices of ${sameAs}`);
    const rows = fresh.map((p) => ({ ...p, id: nextId(db, "prc"), model, contract: null, attribute: null, source: "organization", recorded_at: now() }));
    db.prices.push(...rows);
    return HttpResponse.json(rows, { status: 201 });
  }, "org_manager")),

  // Claude Code's managed prices (docs: Price table > From Claude Code's managed settings)
  http.get(`${API}/price-connections`, member(({ db }) => HttpResponse.json(db.priceConnections), "org_manager")),
  http.post(`${API}/price-connections`, member(async ({ db, request }) => {
    const body = (await request.json()) as { key: string; contract: string; attribute_name: string };
    if (!body.key.trim()) return error(400, "bad_request", "Add an Admin API key with the read:claude_code_managed_settings scope.");
    const contract = db.contracts.find((c) => c.key === body.contract.trim());
    if (!contract) return error(400, "bad_request", `contract: ${body.contract} is not a contract on record`);
    if (contract.provider !== "anthropic") return error(400, "bad_request", `contract ${contract.key} is with ${contract.provider}, not Anthropic`);
    if (!db.attributeNames.some((n) => n.name === body.attribute_name)) return error(400, "bad_request", `attribute_name: ${JSON.stringify(body.attribute_name)} is not an attribute name; add it under Attributes first`);
    if (db.priceConnections.length) return error(409, "conflict", "Claude Code's managed settings are already connected; disconnect them first");
    // The first read, as the job would give it: two groups and everyone else.
    const yours = db.prices.find((p) => p.source === "organization" && p.provider === "anthropic" && (!p.contract || p.contract === contract.key));
    const c: PriceConnection = {
      id: nextId(db, "prc_con"),
      key_hint: `…${body.key.slice(-4)}`,
      contract: contract.key,
      attribute_name: body.attribute_name,
      mode: "rbac_groups",
      last_import_at: now(),
      status: "ok",
      message: null,
      groups: [
        { group_id: "rbac_group_012rppKaSVsmTo6NqRDXQXNF", status: "active", has_pricing: true, multiplier: null, overrides: [{ model: SEED_MODEL, input: "8", output: "40", cache_read: "0.8", cache_write: "10" }], settings_updated_at: "2026-12-01T10:30:00Z", attribute_key: null, people: 0 },
        { group_id: "rbac_group_01KdVq7Wn3Xc8FtR2mPzHj4L", status: "active", has_pricing: true, multiplier: "1.2", overrides: [], settings_updated_at: "2026-11-24T08:00:00Z", attribute_key: null, people: 0 },
        { group_id: "default", status: "active", has_pricing: true, multiplier: "0.85", overrides: [], settings_updated_at: "2026-11-20T09:12:00Z", attribute_key: null, people: 0 },
      ],
      clashes: yours ? [{ group: "default", model: yours.model, kind: yours.kind, imported: "8.5", yours: yours.price_per_million }] : [],
    };
    db.priceConnections.push(c);
    for (const p of db.prices.filter((x) => x.source === "managed" && x.provider === "anthropic" && x.model === SEED_MODEL)) {
      if (c.clashes.some((x) => x.model === p.model && x.kind === p.kind)) continue;
      db.prices.push({ ...p, id: nextId(db, "prc"), source: "imported", contract: contract.key, attribute: null, valid_from: "2026-11-20", price_per_million: String(Number(p.price_per_million) * 0.85), recorded_at: now() });
    }
    return HttpResponse.json(c, { status: 201 });
  }, "org_manager")),
  http.delete(`${API}/price-connections/:id`, member(({ db, params }) => {
    db.priceConnections = db.priceConnections.filter((c) => c.id !== params.id);
    return new HttpResponse(null, { status: 204 });
  }, "org_manager")),
  http.post(`${API}/price-connections/:id/import`, member(({ db, params }) => {
    const c = db.priceConnections.find((x) => x.id === params.id);
    if (!c) return error(404, "not_found", "No such connection.");
    c.last_import_at = now();
    return HttpResponse.json(c, { status: 202 });
  }, "org_manager")),
  http.put(`${API}/price-connections/:id/groups/:group`, member(async ({ db, params, request }) => {
    const c = db.priceConnections.find((x) => x.id === params.id);
    const g = c?.groups.find((x) => x.group_id === params.group);
    if (!c || !g) return error(404, "not_found", "No such group.");
    const body = (await request.json()) as { attribute_key: string | null };
    const key = body.attribute_key?.trim() || null;
    if (key && !db.attributeValues.some((v) => v.name === c.attribute_name && v.key === key)) return error(400, "bad_request", `${c.attribute_name}: ${key} is not a value on record; add it under Attributes first`);
    g.attribute_key = key;
    g.people = key ? db.personAttributes.filter((a) => a.name === c.attribute_name && a.key === key).length : 0;
    if (key && g.overrides.length) {
      const o = g.overrides[0];
      if (o) for (const [kind, rate] of [["input", o.input], ["output", o.output], ["cache_read", o.cache_read], ["cache_write", o.cache_write]] as const) {
        db.prices.push({ id: nextId(db, "prc"), provider: "anthropic", model: o.model, kind, price_per_million: rate, valid_from: "2026-12-01", source: "imported", contract: c.contract, attribute: `${c.attribute_name}: ${key}`, recorded_at: now() });
      }
    }
    return HttpResponse.json(c);
  }, "org_manager")),

  // Bills and reconciliation
  http.get(`${API}/bills`, member(({ db }) => HttpResponse.json(db.bills.map((b) => billView(db, b))), "org_manager")),
  http.post(`${API}/bills`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { provider: string; from: string; to: string; amount: string; currency: string; contract?: string | null; contract_kind?: string | null; fee?: string | null; extra_usage?: string | null; fee_models?: string[] | null };
    if (!body.provider.trim()) return error(400, "bad_request", "Give the provider.");
    if (!/^[a-z0-9_]+$/.test(body.provider.trim())) return error(400, "bad_request", `${JSON.stringify(body.provider.trim())} is not a provider: use lower-case letters, digits and _, such as anthropic`);
    if (!/^\d+(\.\d+)?$/.test(body.amount)) return error(400, "bad_request", "The amount is a decimal number, such as 1000.00.");
    if (!(body.from <= body.to)) return error(400, "bad_request", "The first day is on or before the last.");
    for (const part of [body.fee, body.extra_usage]) if (part && !/^\d+(\.\d+)?$/.test(part)) return error(400, "bad_request", "Fee and extra usage are decimal numbers, such as 200.00.");
    const provider = body.provider.trim();
    const named = db.contracts.find((c) => c.key === body.contract?.trim());
    const kind = named?.kind ?? (body.contract_kind === "flat" ? "flat" : "metered");
    const contract = billContract(db, provider, body.contract, kind);
    const fee = body.fee ? parseDec(body.fee) : null;
    // A contract a bill creates carries no fee of its own (core: contracts_of_records_and_bills).
    ensureContract(db, contract, provider, kind, null);
    const bill: MockBill = { id: nextId(db, "bil"), provider, contract, kind, fee, extra_usage: body.extra_usage ? parseDec(body.extra_usage) : null, from: body.from, to: body.to, amount: parseDec(body.amount), currency: body.currency.toUpperCase(), source: "manual", final: true, recorded_at: now(), recorded_by: me.email };
    // A restated bill keeps the provisioned models of the bill in force unless it names its own.
    const models = body.fee_models ?? db.bills.find((b) => b.contract === bill.contract && b.from === bill.from && b.to === bill.to)?.fee_models;
    if (models) bill.fee_models = models;
    // The same figures as the bill in force change nothing: 200 with that bill (bills/mod.rs `post_bill`).
    const inForce = db.bills.find((b) => b.contract === bill.contract && b.from === bill.from && b.to === bill.to);
    if (inForce && inForce.amount === bill.amount && inForce.currency === bill.currency && inForce.fee === bill.fee && inForce.extra_usage === bill.extra_usage) return HttpResponse.json(billView(db, inForce), { status: 200 });
    db.bills = db.bills.filter((b) => !(b.contract === bill.contract && b.from === bill.from && b.to === bill.to));
    db.bills.push(bill);
    return HttpResponse.json(billView(db, bill), { status: 201 });
  }, "org_manager")),
  // The provisioned models a metered bill's fixed fee goes to (bills/mod.rs `put_fee_models`).
  http.put(`${API}/bills/:id/fee-models`, member(async ({ db, params, request }) => {
    const body = (await request.json()) as { models: string[] };
    const bill = db.bills.find((b) => b.id === params.id);
    if (!bill) return error(404, "not_found", "Not found.");
    if (bill.kind === "flat" || bill.fee === null) return error(400, "bad_request", "Only a metered bill with a fixed fee, such as provisioned throughput, names models. A seat plan's fee follows its own messages; set fixed shares under Contracts instead.");
    const models = [...new Set(body.models.map((name) => name.trim()).filter((name) => name !== ""))];
    if (models.length > 20 || models.some((name) => name.length > 300)) return error(400, "bad_request", "a fixed fee names at most 20 models or deployments, each at most 300 characters");
    bill.fee_models = models;
    return HttpResponse.json(billView(db, bill));
  }, "org_manager")),
  // A CSV file of usage, imported as your own messages (mirrors ingest/http.rs preview_csv, import_csv)
  http.post(`${API}/token-entries/csv/preview`, member(async ({ request }) => {
    const read = readUsageCsv(await request.text());
    if (read.problem) return error(400, "bad_request", read.problem);
    const problems = read.rows.filter((r) => r.problem !== null).map((r) => ({ line: r.line, problem: r.problem ?? "" }));
    return HttpResponse.json({ ready: read.rows.length - problems.length, problems });
  })),
  http.post(`${API}/token-entries/csv`, member(async ({ db, me, request }) => {
    const read = readUsageCsv(await request.text());
    if (read.problem) return error(400, "bad_request", read.problem);
    const first = read.rows.find((r) => r.problem !== null);
    if (first) return error(400, "bad_request", `line ${String(first.line)}: ${first.problem ?? ""}; nothing was saved`);
    const sessions = usageSessions(read.rows, me.email, () => nextId(db, "ses_csv"));
    db.sessions.push(...sessions);
    const token_entries = sessions.map((session) => {
      const costs = session.messages.map((m) => messageCost(db, m).nanos);
      const priced = costs.filter((c): c is number => c !== null);
      return { session_id: session.session_id, messages: session.messages.length, cost: priced.length ? decFull(priced.reduce((a, b) => a + b, 0)) : null, currency: "USD", label: labelOf(session.ruleTags), unknown_tags: [], not_priced_yet: costs.length - priced.length, unpriced_kinds: [] };
    });
    return HttpResponse.json({ token_entries }, { status: 201 });
  })),
  // A CSV bill file: what it holds, then the upload (mirrors integrations/bill_uploads.rs)
  http.post(`${API}/bills/csv/preview`, member(async ({ db, url, request }) => {
    const read = readBillCsv(await request.text(), url.searchParams.get("cloud"), url.searchParams.get("month"));
    if (read.problem) return HttpResponse.json({ bills: [], problem: read.problem });
    // Each bill against the bill in force for the contract it goes to, as the service does.
    const refused = csvTerms(db, read.bills);
    if (typeof refused === "string") return HttpResponse.json({ bills: [], problem: { row: null, column: null, message: refused } });
    const bills = read.bills.map((b, i) => {
      const { contract } = refused[i] ?? { contract: "" };
      const current = db.bills.find((x) => x.contract === contract && x.from === b.from && x.to === b.to);
      const in_force = current ? { amount: dec(current.amount), currency: current.currency, same: current.amount === b.amount && current.currency === b.currency } : null;
      return { provider: b.provider, from: b.from, to: b.to, amount: dec(b.amount), currency: b.currency, exchange_rate: b.exchange_rate, lines: b.lines, contract, fee: b.fee === null ? null : dec(b.fee), in_force };
    });
    return HttpResponse.json({ bills, problem: null });
  }, "org_manager")),
  http.post(`${API}/bills/csv`, member(async ({ db, me, url, request }) => {
    const read = readBillCsv(await request.text(), url.searchParams.get("cloud"), url.searchParams.get("month"));
    if (read.problem) return error(400, "bad_request", `${describeProblem(read.problem)} Nothing was saved.`);
    const terms = csvTerms(db, read.bills);
    if (typeof terms === "string") return error(400, "bad_request", `${terms} Nothing was saved.`);
    const stored = [];
    let changed = 0;
    for (const [i, b] of read.bills.entries()) {
      const { contract, kind } = terms[i] ?? { contract: "", kind: "metered" };
      const same = (x: MockBill) => x.contract === contract && x.from === b.from && x.to === b.to;
      const current = db.bills.find(same);
      if (current && current.amount === b.amount && current.currency === b.currency && current.fee === b.fee && current.extra_usage === b.extra_usage) {
        stored.push(billView(db, current));
        continue;
      }
      ensureContract(db, contract, b.provider, kind, null);
      const bill: MockBill = { id: nextId(db, "bil"), provider: b.provider, contract, kind, fee: b.fee, extra_usage: b.extra_usage, from: b.from, to: b.to, amount: b.amount, currency: b.currency, source: "csv", final: true, recorded_at: now(), recorded_by: me.email };
      db.bills = db.bills.filter((x) => !same(x));
      db.bills.push(bill);
      changed += 1;
      stored.push(billView(db, bill));
    }
    return HttpResponse.json({ bills: stored, changed }, { status: 201 });
  }, "org_manager")),
  http.get(`${API}/bill-connections`, member(({ db }) => HttpResponse.json(db.connections), "org_manager")),
  http.post(`${API}/bill-connections`, member(async ({ db, request }) => {
    const body = (await request.json()) as { provider: "anthropic_enterprise" | "anthropic_console" | "openai"; key: string };
    if (body.key.trim().length < 12) return error(400, "bad_request", "That does not look like an admin key.");
    const c = { id: nextId(db, "con"), provider: body.provider, key_hint: `${body.key.slice(0, 7)}…${body.key.slice(-4)}`, status: "ok" as const, last_pull_at: null, message: null };
    db.connections.push(c);
    return HttpResponse.json(c, { status: 201 });
  }, "org_manager")),
  http.delete(`${API}/bill-connections/:id`, member(({ db, params }) => {
    db.connections = db.connections.filter((c) => c.id !== params.id);
    return new HttpResponse(null, { status: 204 });
  }, "org_manager")),
  http.post(`${API}/bill-connections/:id/pull`, member(({ db, params }) => {
    const c = db.connections.find((x) => x.id === params.id);
    if (!c) return error(404, "not_found", "No such connection.");
    c.last_pull_at = now();
    return HttpResponse.json(c, { status: 202 });
  }, "org_manager")),
  http.get(`${API}/reconciliation`, member(({ db }) =>
    HttpResponse.json(db.bills.flatMap((b) => {
      const figures = reconciliationOf(db, b);
      return figures ? [{ bill_id: b.id, provider: b.provider, from: b.from, to: b.to, final: b.final, ...figures }] : [];
    })),
  "org_manager")),
  http.get(`${API}/contracts`, member(({ db }) => HttpResponse.json(db.contracts.map(contractView)))),
  // Mirrors contracts/mod.rs `send_sign_in`: an organization rule on organization.id; the sign-in's contract goes.
  http.post(`${API}/contracts/:key/send`, member(async ({ db, params, request }) => {
    const body = (await request.json()) as { to: string };
    const from = db.contracts.find((c) => c.key === params.key && c.signed_in);
    if (!from) return error(400, "bad_request", `${String(params.key)} is not a sign-in's own contract; set a contract on its sessions instead`);
    const to = db.contracts.find((c) => c.key === body.to.trim() && c.provider === from.provider && !c.signed_in);
    if (!to) return error(400, "bad_request", `contract: ${body.to} is not another contract of the same provider; add it first`);
    const short = from.key.replace(/^anthropic-/, "");
    const rule = { id: `rul_${short}`, name: `Claude sign-in ${short} is ${to.key}`, scope: "organization", order: 10 * (db.rules.length + 1), signal: "organization.id", pattern: `(?i)^${short}`, tag_name: "contract", key: to.key, recorded_at: now() };
    db.rules.push(rule);
    db.contracts = db.contracts.filter((c) => c !== from);
    return HttpResponse.json(rule, { status: 201 });
  }, "org_manager")),
  // Mirrors contracts/mod.rs `take_no_contract`: the bill's contract by hand on every session with a message of its provider in its days and no contract.
  http.post(`${API}/bills/:id/take-no-contract`, member(({ db, me, params }) => {
    const bill = db.bills.find((b) => b.id === params.id);
    if (!bill) return error(404, "not_found", "Not found.");
    const provider = db.contracts.find((c) => c.key === bill.contract)?.provider ?? bill.provider;
    // A seat plan takes no session sent with an API key (ADR 0045).
    const flat = (db.contracts.find((c) => c.key === bill.contract)?.kind ?? bill.kind) === "flat";
    const sessions = [...new Set(lines(db).filter((l) => l.day >= bill.from && l.day <= bill.to && !l.contract && l.message.provider === provider && !(flat && sentWithApiKey(l.session.signals))).map((l) => l.session.session_id))];
    if (sessions.length > 1000) return error(400, "bad_request", `${String(sessions.length)} sessions have no contract; set them on the review list, or add a rule`);
    for (const session_id of sessions) {
      const a = { id: nextId(db, "con"), session_id, contract: bill.contract, recorded_at: now(), by: me.email };
      db.contractAssignments.push(a);
      record(db, "contract assignment", { session_id, contract: bill.contract }, me.email, a.id);
    }
    return HttpResponse.json({ contract: bill.contract, sessions: sessions.length }, { status: 201 });
  }, "org_manager")),
  http.post(`${API}/contract-assignments`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { contract: string; sessions: string[] };
    if (!body.sessions.length || body.sessions.length > 1000) return error(400, "bad_request", "name 1 to 1000 sessions");
    const contract = body.contract.trim();
    if (!db.contracts.some((c) => c.key === contract)) return error(400, "bad_request", `contract: ${contract} is not a contract on record; add it first`);
    const found = [];
    for (const id of body.sessions) {
      const s = db.sessions.find((x) => x.session_id === id.trim());
      if (!s) return error(404, "not_found", "No such session.");
      if (!mayAssign(db, me, s)) return error(403, "forbidden", "this needs assign on a filter the session is in");
      found.push(s);
    }
    for (const s of found) {
      const a = { id: nextId(db, "con"), session_id: s.session_id, contract, recorded_at: now(), by: me.email };
      db.contractAssignments.push(a);
      record(db, "contract assignment", { session_id: s.session_id, contract }, me.email, a.id);
    }
    return HttpResponse.json({ contract, sessions: found.length }, { status: 201 });
  })),

  // Reports
  http.get(`${API}/reports/cost`, member(({ db, me, url }) => {
    const w = windowOf(url);
    if (w instanceof Response) return w;
    const q = reportSetup(url);
    const ls = visibleLines(db, me, q.filter, w, q.approved);
    const total = costOf(ls);
    const fees = seatFees(db, me, q.filter, w, q.by);
    const grouped = groups(ls, q.by);
    const unexplained = unexplainedBills(db, me, q.filter, w, q.by);
    for (const key of [...(fees.rows?.keys() ?? []), ...(unexplained.rows?.keys() ?? [])]) if (!grouped.has(key)) grouped.set(key, []);
    const paidOf = paidByFees(db, w);
    const paidTotal = ls.reduce((sum, l) => sum + paidOf(l), 0);
    const rows = [...grouped.entries()].map(([key, group]) => {
      const amount = costOf(group);
      const paid = group.reduce((sum, l) => sum + paidOf(l), 0);
      const share = total ? (amount / total).toFixed(6) : "0";
      const fee = fees.rows ? (fees.rows.get(key) ?? 0) : null;
      const seat_fees = fee === null ? null : q.share ? (fees.total ? (fee / fees.total).toFixed(6) : "0") : dec(fee);
      const open = unexplained.rows ? (unexplained.rows.get(key) ?? 0) : null;
      const unexplained_bills = open === null ? null : q.share ? (unexplained.total ? (open / unexplained.total).toFixed(6) : "0") : dec(open);
      // The value's title on record when the grouping is a tag or attribute name (reports/mod.rs `title_of`).
      const title = key === null || !q.by ? null : (db.tagValues.find((t) => t.name === q.by && t.key === key)?.title ?? db.attributeValues.find((a) => a.name === q.by && a.key === key)?.title ?? null);
      // Usage a plan's fee paid counts once, inside the fee.
      const with_fees = fee === null || open === null || q.share ? null : dec(amount - paid + fee + open);
      const paid_by_fees = with_fees === null ? null : dec(paid);
      return { key, title, amount: q.share ? share : dec(amount), amount_exact: decFull(amount), share, messages: new Set(group.map((l) => l.message.message_id)).size, seat_fees, unexplained_bills, paid_by_fees, with_fees };
    });
    const report: CostReport = {
      as_of: q.as_of,
      from: w.from,
      to: w.to,
      filter: q.filter,
      by: q.by,
      currency: "USD",
      view: q.share ? "share" : "money",
      total: dec(total),
      total_exact: decFull(total),
      rows,
      count_errors: new Set(ls.filter((l) => l.costLabel === "count_error").map((l) => l.message.message_id)).size,
      not_priced_models: [...new Set(ls.filter((l) => l.costLabel === "not_priced_yet").map((l) => `${l.message.provider}/${l.message.model}`))],
      not_priced_yet: notPricedYet(ls.filter((l) => l.costLabel === "not_priced_yet").map((l) => l.message)),
      unpriced_kinds: [...new Set(ls.flatMap((l) => l.unpricedKinds))].sort(),
      ...contractParts(db, ls, total, q.share),
      seat_fees: dec(fees.total),
      seat_fee_plans: fees.seatPlans(q.share),
      unexplained_bills: dec(unexplained.total),
      paid_by_fees: dec(paidTotal),
      with_fees: dec(total - paidTotal + fees.total + unexplained.total),
    };
    return HttpResponse.json(report);
  })),
  http.get(`${API}/reports/deviation`, member(({ db, me, url }) => {
    const w = windowOf(url);
    if (w instanceof Response) return w;
    const q = reportSetup(url);
    const ls = visibleLines(db, me, q.filter, w, q.approved);
    const rows = [...groups(ls, q.by).entries()].map(([key, group]) => {
      const filter = rowFilter(q.filter, q.by, key);
      const cost = costOf(group);
      const plan = planOf(db, filter, w);
      const estimate = acceptedFor(db, filter);
      const delta = plan === null ? null : plan - cost;
      return { key, filter, cost: dec(cost), plan: plan === null ? null : dec(plan), deviation: delta === null ? null : dec(delta), favourable: delta === null ? null : delta >= 0, label: delta ? (estimate?.label ?? null) : null };
    });
    const report: DeviationReport = { as_of: q.as_of, from: w.from, to: w.to, filter: q.filter, by: q.by, currency: "USD", rows };
    return HttpResponse.json(report);
  })),
  http.get(`${API}/reports/forecast`, member(({ db, me, url }) => {
    const w = windowOf(url);
    if (w instanceof Response) return w;
    const q = reportSetup(url);
    const past = forecastPast(w);
    const pastLines = past.map((p) => visibleLines(db, me, q.filter, p, q.approved));
    const keys = [...new Set(pastLines.flatMap((ls) => ls.map((l) => (q.by ? keyOf(l, q.by) : null))))];
    const rows = keys.map((key) => {
      const filter = rowFilter(q.filter, q.by, key);
      const costs = pastLines.map((ls) => costOf(ls.filter((l) => contains(l.tags, filter) && (!q.by || keyOf(l, q.by) === key))));
      const perDay = costs.reduce((a, b) => a + b, 0) / past.reduce((n, p) => n + days(p), 0);
      return { key, filter, forecast: dec(perDay * days(w)), past: past.map((p, i) => ({ from: p.from, to: p.to, cost: dec(costs[i] ?? 0) })) };
    });
    const report: ForecastReport = { as_of: q.as_of, from: w.from, to: w.to, filter: q.filter, by: q.by, currency: "USD", rows };
    return HttpResponse.json(report);
  })),
  http.get(`${API}/reports/saved`, member(({ db }) => HttpResponse.json(db.saved))),
  http.post(`${API}/reports/saved`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { name: string; by?: string | null; filter?: Tags; from?: string | null; to?: string | null };
    if (!body.name.trim()) return error(400, "bad_request", "Give the report a name.");
    const saved = { id: nextId(db, "rep"), name: body.name.trim(), by: body.by ?? null, filter: body.filter ?? {}, from: body.from ?? null, to: body.to ?? null, created_at: now(), created_by: me.email };
    db.saved.push(saved);
    return HttpResponse.json(saved, { status: 201 });
  })),

  // Rules
  http.get(`${API}/rules`, member(({ db, me }) => HttpResponse.json(db.rules.filter((r) => r.scope === "organization" || r.scope === me.email).sort((a, b) => (a.scope === "organization" ? 0 : 1) - (b.scope === "organization" ? 0 : 1) || a.order - b.order)))),
  http.post(`${API}/rules`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as NewRule;
    const problem = ruleProblem(db, body);
    if (problem) return error(400, "bad_request", problem);
    const org = db.rules.filter((r) => r.scope === "organization");
    const rule: Rule = { id: nextId(db, "rul"), name: body.name.trim(), signal: body.signal, pattern: body.pattern, tag_name: body.tag_name, key: body.key ?? null, order: body.order ?? org.length + 1, scope: "organization", recorded_at: now() };
    db.rules.push(rule);
    record(db, "rule", rule, me.email, rule.id);
    runBack(db, rule);
    return HttpResponse.json(rule, { status: 201 });
  }, "people_manager")),
  http.get(`${API}/me/rules`, member(({ db, me }) => HttpResponse.json(db.rules.filter((r) => r.scope === me.email)))),
  http.put(`${API}/me/rules`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as NewRule[];
    for (const r of body) {
      const problem = ruleProblem(db, r);
      if (problem) return error(400, "bad_request", problem);
    }
    const old = db.rules.filter((r) => r.scope === me.email);
    db.rules = db.rules.filter((r) => r.scope !== me.email);
    const mine = body.map((r, i): Rule => ({ id: old.find((o) => o.name === r.name)?.id ?? nextId(db, "rul"), name: r.name.trim(), signal: r.signal, pattern: r.pattern, tag_name: r.tag_name, key: r.key ?? null, order: i + 1, scope: me.email, recorded_at: now() }));
    db.rules.push(...mine);
    for (const r of mine) runBack(db, r);
    return HttpResponse.json(mine);
  })),

  // API tokens, Jira, the raw export
  http.get(`${API}/api-tokens/refused`, member(({ db, me }) => HttpResponse.json((db.refusedTokens ?? []).filter((t) => me.role === "org_manager" || t.person_id === me.id)))),
  http.get(`${API}/api-tokens`, member(({ db, me }) => HttpResponse.json(db.tokens.filter((t) => me.role === "org_manager" || t.person_id === me.id)))),
  http.post(`${API}/api-tokens`, member(async ({ db, me, request }) => {
    const body = (await request.json()) as { kind: "service" | "read" | "organization" | "cli"; name?: string; person_id?: string | null; gateway?: boolean };
    if (body.kind === "organization" && me.role !== "org_manager") return error(403, "forbidden", "Only an org manager creates an organization token.");
    if (body.person_id && body.kind !== "organization") return error(400, "bad_request", "Only an organization token is made for one person.");
    if (body.person_id && !db.people.some((p) => p.id === body.person_id && p.status !== "removed")) return error(400, "bad_request", "The token's person must be a member of the organization.");
    if (body.gateway && (body.kind !== "organization" || body.person_id)) return error(400, "bad_request", "Only an organization token for everyone is a gateway token.");
    const secret = `tc_${body.kind.slice(0, 3)}_${crypto.randomUUID().replace(/-/g, "")}`;
    const token = { id: nextId(db, "tok"), name: body.name?.trim() || body.kind, kind: body.kind, person_id: body.person_id ?? me.id, shown_prefix: secret.slice(0, 11), created_at: now(), last_used_at: null, needs_owner: false, pins_person: Boolean(body.person_id), gateway: Boolean(body.gateway) };
    db.tokens.push(token);
    return HttpResponse.json({ ...token, token: secret }, { status: 201 });
  })),
  http.post(`${API}/api-tokens/for-people`, member(async ({ db, me, request }) => {
    if (me.role !== "org_manager") return error(403, "forbidden", "Only an org manager creates organization tokens.");
    const body = (await request.json()) as { emails?: string[]; name?: string };
    const active = db.people.filter((p) => p.status !== "removed");
    const has = (id: string) => db.tokens.some((t) => t.kind === "organization" && t.pins_person && t.person_id === id);
    let chosen = active.filter((p) => !has(p.id));
    let skipped = active.filter((p) => has(p.id)).map((p) => p.email);
    if (body.emails) {
      const wanted = [...new Set(body.emails.map((e) => e.trim().toLowerCase()))];
      const unknown = wanted.filter((e) => !active.some((p) => p.email.toLowerCase() === e));
      if (unknown.length) return error(400, "bad_request", `Not a member: ${unknown.join(", ")}. Invite them first; nothing was created.`);
      chosen = active.filter((p) => wanted.includes(p.email.toLowerCase()));
      skipped = [];
    }
    const name = body.name?.trim() || "telemetry";
    const created = chosen.map((p) => {
      const secret = `tc_org_${crypto.randomUUID().replace(/-/g, "")}`;
      const token = { id: nextId(db, "tok"), name, kind: "organization" as const, person_id: p.id, shown_prefix: secret.slice(0, 11), created_at: now(), last_used_at: null, needs_owner: false, pins_person: true, gateway: false };
      db.tokens.push(token);
      return { ...token, email: p.email, token: secret };
    });
    return HttpResponse.json({ created, skipped }, { status: 201 });
  })),
  http.delete(`${API}/api-tokens/:id`, member(({ db, me, params }) => {
    const token = db.tokens.find((t) => t.id === params.id && (me.role === "org_manager" || t.person_id === me.id));
    if (!token) return error(404, "not_found", "not found");
    if (token.kind === "organization" && me.role !== "org_manager") return error(403, "forbidden", "Only an org manager revokes an organization token, also one made for you.");
    db.tokens = db.tokens.filter((t) => t.id !== params.id);
    return new HttpResponse(null, { status: 204 });
  })),
  http.get(`${API}/tag-sources`, member(({ db }) => HttpResponse.json(db.tagSources))),
  http.post(`${API}/tag-sources`, member(async ({ db, request }) => {
    const body = (await request.json()) as { kind: "jira"; site: string; token: string; email?: string | null };
    if (!/^https:\/\/[a-z0-9-]+\.atlassian\.net\/?$/.test(body.site.trim())) return error(400, "bad_request", "The address is your Jira Cloud site, such as https://acme.atlassian.net.");
    if (!body.email?.trim()) return error(400, "bad_request", "Give the email of the Atlassian account the API token belongs to.");
    if (body.token.trim().length < 8) return error(400, "bad_request", "That does not look like an API token.");
    const system = { id: nextId(db, "tks"), kind: "jira" as const, site: body.site.trim().replace(/\/$/, ""), key_hint: `…${body.token.slice(-4)}`, status: "ok" as const, last_sync_at: null, message: null, mappings: [] };
    db.tagSources.push(system);
    return HttpResponse.json(system, { status: 201 });
  }, "org_manager")),
  http.delete(`${API}/tag-sources/:id`, member(({ db, params }) => {
    db.tagSources = db.tagSources.filter((t) => t.id !== params.id);
    return new HttpResponse(null, { status: 204 });
  }, "org_manager")),
  http.get(`${API}/tag-sources/:id/projects`, member(({ db, params }) => {
    if (!db.tagSources.some((t) => t.id === params.id)) return error(404, "not_found", "No such tag source.");
    return HttpResponse.json([{ key: "KD", name: "Kestrel Delivery" }, { key: "OPS", name: "Operations" }]);
  }, "org_manager")),
  http.put(`${API}/tag-sources/:id/mappings`, member(async ({ db, params, request }) => {
    const system = db.tagSources.find((t) => t.id === params.id);
    if (!system) return error(404, "not_found", "No such tag source.");
    const mappings = (await request.json()) as TicketMapping[];
    for (const m of mappings) if (!db.tagValues.some((v) => v.name === "project" && v.key === m.project)) return error(400, "bad_request", `project: ${m.project} is not a tag value.`);
    system.mappings = mappings;
    return HttpResponse.json(system);
  }, "org_manager")),
  http.post(`${API}/tag-sources/:id/sync`, member(({ db, params }) => {
    const system = db.tagSources.find((t) => t.id === params.id);
    if (!system) return error(404, "not_found", "No such tag source.");
    system.last_sync_at = now();
    for (const v of db.tagValues) if (v.name === "feature" && v.key.startsWith("KD-")) Object.assign(v, { source_id: `100${v.key.slice(3)}`, source_status: v.key === "KD-1" ? "done" : "in progress" });
    return HttpResponse.json(system, { status: 202 });
  }, "org_manager")),
  http.get(`${API}/exports/raw`, member(() => new HttpResponse(new Blob(["PK"]), { headers: { "content-type": "application/zip" } }), "org_manager")),

  ...enterpriseHandlers({ API, member, fail: error, now }),
];

function ruleProblem(db: Db, rule: NewRule): string | null {
  if (!rule.name.trim()) return "Give the rule a name.";
  // Signals are open: any name without spaces is read as it came.
  if (!rule.signal.trim() || /\s/.test(rule.signal.trim())) return `${JSON.stringify(rule.signal)} is not a signal.`;
  try {
    new RegExp(rule.pattern);
  } catch {
    return "The pattern is not a regular expression.";
  }
  if (rule.tag_name === "contract") return rule.key && !db.contracts.some((c) => c.key === rule.key) ? `contract: ${rule.key} is not a contract on record.` : null;
  if (!db.tagNames.some((n) => n.name === rule.tag_name)) return `${rule.tag_name} is not a tag name.`;
  if (rule.key && !db.tagValues.some((v) => v.name === rule.tag_name && v.key === rule.key)) return `${rule.tag_name}: ${rule.key} is not a tag value.`;
  return null;
}

/** The messages of a report not priced yet, with their tokens by kind. */
function notPricedYet(messages: { message_id: string; tokens: object | null }[]): { messages: number; tokens: Record<string, number> } {
  const seen = new Map(messages.map((m) => [m.message_id, m]));
  const tokens: Record<string, number> = {};
  for (const m of seen.values()) for (const [kind, count] of Object.entries(m.tokens ?? {}) as [string, number][]) if (count) tokens[kind] = (tokens[kind] ?? 0) + count;
  return { messages: seen.size, tokens };
}

// `contract` is always a tag name, last among the built-in ones, as the
// service lists it.
function withContractName(names: { name: string; built_in: boolean }[]): { name: string; built_in: boolean }[] {
  if (names.some((n) => n.name === "contract")) return names;
  const at = names.findIndex((n) => !n.built_in);
  const cut = at < 0 ? names.length : at;
  return [...names.slice(0, cut), { name: "contract", built_in: true }, ...names.slice(cut)];
}
