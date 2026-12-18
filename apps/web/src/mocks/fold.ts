// The mock service's fold of the example organization: the cost of a
// message from the price table, the full tag set of a split, C(F, w), plans,
// shares and deviations. It follows the docs' formulas so the screens show
// what the service computes (docs: How it works, Plans and estimates).

import type { Member, Part, Session, Submitted, Tags } from "@/api/contract";
import { toWireDecimal } from "@/lib/money";
import type { Db, MockEstimate, MockMessage, MockSession, Tokens } from "./seed";

export const NANOS = 1e9;

/** Nanos of US dollars as the service's decimal string. */
export function dec(nanos: number): string {
  return toWireDecimal({ nanos: Math.round(nanos), currency: "USD" });
}

/** Nanos of US dollars with every digit, at least two decimals, as the
 * service writes `amount_exact`: `0.0051`, `3.00`. */
export function decFull(nanos: number): string {
  const n = BigInt(Math.round(nanos));
  const size = n < 0n ? -n : n;
  const whole = (size / 1_000_000_000n).toString();
  const fraction = (size % 1_000_000_000n).toString().padStart(9, "0").replace(/0+$/, "").padEnd(2, "0");
  return `${n < 0n ? "-" : ""}${whole}.${fraction}`;
}

export function parseDec(text: string): number {
  return Math.round(Number(text) * NANOS);
}

export function filterKey(tags: Tags): string {
  return Object.keys(tags)
    .sort()
    .map((k) => `${k}:${tags[k] ?? ""}`)
    .join(",");
}

export function contains(tags: Tags, filter: Tags): boolean {
  return Object.entries(filter).every(([name, value]) => tags[name] === value);
}

/**
 * The price per million in nanos for a kind on a day. A row for the
 * message's contract wins over a row for every contract, then the latest
 * day, then an organization row over a managed one.
 */
function ownPrice(db: Db, m: MockMessage, kind: string, contract: string | null): number | null {
  const day = m.at.slice(0, 10);
  const rows = db.prices
    .filter((r) => r.provider === m.provider && r.model === m.model && r.kind === kind && r.valid_from <= day && (!r.contract || r.contract === contract))
    .sort((a, b) => (a.contract ? 1 : 0) - (b.contract ? 1 : 0) || a.valid_from.localeCompare(b.valid_from) || (a.source === "organization" ? 1 : -1));
  const row = rows.at(-1);
  return row ? parseDec(row.price_per_million) : null;
}

/** The kind priced the same way when a kind has no row of its own: a cache write of unknown duration is priced as 5 minutes. */
function pricedAs(kind: string): string | null {
  if (kind === "cache_write") return "cache_write_5m";
  if (kind === "cache_write_5m") return "cache_write";
  return null;
}

function priceOf(db: Db, m: MockMessage, kind: string, contract: string | null): number | null {
  const alias = pricedAs(kind);
  return ownPrice(db, m, kind, contract) ?? (alias ? ownPrice(db, m, alias, contract) : null);
}

/** The kinds summed into the cost: every kind with tokens, except a plain cache write when the 5-minute or 1-hour counts are given too. */
function summed(tokens: Tokens): [string, number][] {
  const finer = (tokens.cache_write_5m ?? 0) > 0 || (tokens.cache_write_1h ?? 0) > 0;
  return Object.entries(tokens).filter(([kind, count]) => count > 0 && !(finer && kind === "cache_write"));
}

export interface MessageCost {
  nanos: number | null;
  label: "priced" | "count_error" | "not_priced_yet";
  /** Kinds with tokens and no price, left out of the amount. */
  unpriced_kinds: string[];
}

/**
 * C(e): `null` with the reason when there is none, never zero. Only kinds
 * with a price row are summed; the others are listed and leave the rest
 * priced. A model the table does not have is not priced yet.
 */
export function messageCost(db: Db, m: MockMessage, contract: string | null = null): MessageCost {
  if (!m.tokens) return { nanos: null, label: "count_error", unpriced_kinds: [] };
  const day = m.at.slice(0, 10);
  if (!db.prices.some((r) => r.provider === m.provider && r.model === m.model && r.valid_from <= day)) return { nanos: null, label: "not_priced_yet", unpriced_kinds: [] };
  let total = 0;
  let pricedAny = false;
  const unpriced: string[] = [];
  for (const [kind, count] of summed(m.tokens)) {
    const p = priceOf(db, m, kind, contract);
    if (p === null) {
      unpriced.push(kind);
      continue;
    }
    pricedAny = true;
    total += (count * p) / 1_000_000;
  }
  if (!pricedAny && unpriced.length) return { nanos: null, label: "not_priced_yet", unpriced_kinds: [] };
  return { nanos: total, label: "priced", unpriced_kinds: unpriced.sort() };
}

/** A person's attributes, with their defaults. */
export function attributesOf(db: Db, email: string): Tags {
  const person = db.people.find((p) => p.email === email);
  return closeAttributes(db, person?.attributes ?? {});
}

export function closeAttributes(db: Db, attributes: Tags): Tags {
  const out: Tags = { ...attributes };
  for (let i = 0; i < 4; i += 1) {
    for (const [name, key] of Object.entries(out)) {
      const v = db.attributeValues.find((a) => a.name === name && a.key === key);
      for (const [dn, dk] of Object.entries(v?.defaults ?? {})) if (!(dn in out)) out[dn] = dk;
    }
  }
  return out;
}

/** T*(s): the split's tags closed under defaults, with the person and their attributes. */
export function fullTags(db: Db, tags: Tags, email: string): Tags {
  const out: Tags = { ...tags };
  for (let i = 0; i < 4; i += 1) {
    for (const [name, key] of Object.entries(out)) {
      const v = db.tagValues.find((t) => t.name === name && t.key === key);
      for (const [dn, dk] of Object.entries(v?.defaults ?? {})) if (!(dn in out)) out[dn] = dk;
    }
  }
  return { ...out, person: email, ...attributesOf(db, email) };
}

export function labelOf(tags: Tags): Part["label"] {
  if (tags.feature) return "direct";
  if (tags.project) return "project_overhead";
  return "organization_overhead";
}

/** The split in force on a session: a hand split, or one part on what the rules found. */
export function splitOf(db: Db, s: MockSession): { parts: { bp: number; tags: Tags }[]; by: "hand" | "rule" | "default" } {
  const hand = db.splits.filter((x) => x.session_id === s.session_id).at(-1);
  if (hand) return { parts: hand.parts, by: "hand" };
  const keys = Array.isArray(s.signals.keys) ? (s.signals.keys as string[]) : [];
  if (!s.ruleTags.feature && keys.length > 1) {
    // Several features named and nobody decided: equal fractions.
    const bp = Math.floor(10_000 / keys.length);
    return { parts: keys.map((key, i) => ({ bp: i === 0 ? 10_000 - bp * (keys.length - 1) : bp, tags: { feature: key } })), by: "default" };
  }
  return { parts: [{ bp: 10_000, tags: s.ruleTags }], by: Object.keys(s.ruleTags).length ? "rule" : "default" };
}

/** Whether the agent reported an API key: `sign_in: api-key`, or Claude Code's own route with no signed-in organization (core: rules::sent_with_api_key). */
export function sentWithApiKey(signals: Record<string, unknown>): boolean {
  const text = (name: string) => (typeof signals[name] === "string" ? signals[name].trim() : undefined);
  if (text("organization.id")) return false;
  const signIn = text("sign_in");
  if (signIn !== undefined) return signIn.toLowerCase() === "api-key";
  return text("anthropic.provider") === "firstParty";
}

/**
 * The contract of a message and how it was found: by hand on the session, a
 * rule, or the provider having one contract only. `null` when none fits.
 */
export function contractOf(db: Db, s: MockSession, m: MockMessage): { key: string; by: "hand" | "rule" | "fallback" } | null {
  const hand = db.contractAssignments.filter((a) => a.session_id === s.session_id).at(-1);
  if (hand) return { key: hand.contract, by: "hand" };
  if (s.ruleContract) return { key: s.ruleContract, by: "rule" };
  // A sign-in's own contract is never the fallback (core: State::is_signed_in_contract),
  // nor a seat plan for a message the agent reports was sent with an API key (ADR 0045).
  const apiKey = sentWithApiKey(s.signals);
  const own = db.contracts.filter((c) => c.provider === m.provider && !c.signed_in && !(apiKey && c.kind === "flat"));
  const only = own.length === 1 ? own[0] : undefined;
  return only ? { key: only.key, by: "fallback" } : null;
}

/** One line of the fold: a fraction of one message on one tag set. */
export interface Line {
  session: MockSession;
  message: MockMessage;
  bp: number;
  assigned: Tags;
  tags: Tags;
  nanos: number | null;
  costLabel: string;
  /** Kinds of the message with tokens and no price, left out of its cost. */
  unpricedKinds: string[];
  day: string;
  contract: { key: string; by: "hand" | "rule" | "fallback" } | null;
}

export function lines(db: Db): Line[] {
  const out: Line[] = [];
  for (const s of db.sessions) {
    const split = splitOf(db, s);
    for (const m of s.messages) {
      const contract = contractOf(db, s, m);
      const cost = messageCost(db, m, contract?.key ?? null);
      for (const part of split.parts) {
        out.push({
          session: s,
          message: m,
          bp: part.bp,
          assigned: part.tags,
          tags: fullTags(db, part.tags, s.person),
          nanos: cost.nanos === null ? null : (cost.nanos * part.bp) / 10_000,
          costLabel: cost.label,
          unpricedKinds: cost.unpriced_kinds,
          day: m.at.slice(0, 10),
          contract,
        });
      }
    }
  }
  return out;
}

/** The filters a person views: their role's and their grants of view. */
export function viewFilters(db: Db, me: Member): Tags[] {
  if (me.role === "org_manager") return [{}];
  const own = [{ person: me.email }];
  const granted = db.grants.filter((g) => g.person === me.email && g.capability === "view").map((g) => g.filter);
  return me.role === "people_manager" ? [...own, ...me.filters.map((f) => f), ...granted] : [...own, ...granted];
}

export function canSee(db: Db, me: Member, tags: Tags): boolean {
  return viewFilters(db, me).some((f) => contains(tags, f));
}

/** Where a person's session stands with submit and approval. */
export function submittedOf(db: Db, s: MockSession): Submitted {
  const day = s.started_at.slice(0, 10);
  const sub = db.submissions.find((x) => x.person === s.person && x.from <= day && day <= x.to);
  if (!sub) return "open";
  return sub.status === "approved" ? "approved" : sub.status === "rejected" ? "rejected" : "submitted";
}

export interface Window {
  from: string;
  to: string;
}

export function visibleLines(db: Db, me: Member, filter: Tags, w: Window, approved = false): Line[] {
  return lines(db).filter((l) => l.day >= w.from && l.day <= w.to && contains(l.contract ? { ...l.tags, contract: l.contract.key } : l.tags, filter) && canSee(db, me, l.tags) && (!approved || submittedOf(db, l.session) === "approved"));
}

/** C(F, w) over lines with a cost. */
export function costOf(ls: Line[]): number {
  return ls.reduce((sum, l) => sum + (l.nanos ?? 0), 0);
}

const DAY = 86_400_000;
export function days(w: Window): number {
  return Math.round((Date.parse(w.to) - Date.parse(w.from)) / DAY) + 1;
}
function overlap(a: Window, b: Window): number {
  const from = a.from > b.from ? a.from : b.from;
  const to = a.to < b.to ? a.to : b.to;
  return to < from ? 0 : days({ from, to });
}

export function acceptedFor(db: Db, tags: Tags): MockEstimate | undefined {
  const id = db.accepted[filterKey(tags)];
  return db.estimates.find((e) => e.id === id);
}

/** P(F, w): the accepted estimate spread by days, or a person's shares. */
export function planOf(db: Db, filter: Tags, w: Window): number | null {
  const names = Object.keys(filter);
  if (names.length === 1 && filter.person) {
    const shares = db.shares.filter((s) => s.person === filter.person);
    if (!shares.length) return null;
    let total = 0;
    for (const share of shares) {
      const est = acceptedFor(db, { project: share.project });
      if (!est) continue;
      const covered = { from: share.from > w.from ? share.from : w.from, to: share.to && share.to < w.to ? share.to : w.to };
      if (covered.to < covered.from) continue;
      total += Number(share.fraction) * spread(est, covered);
    }
    return total;
  }
  const est = acceptedFor(db, filter);
  return est ? spread(est, w) : null;
}

function spread(est: MockEstimate, w: Window): number {
  return (est.median * overlap(est, w)) / days(est);
}

export function sessionView(db: Db, s: MockSession): Session {
  const split = splitOf(db, s);
  const costs = s.messages.map((m) => messageCost(db, m, contractOf(db, s, m)?.key ?? null));
  const total = costs.reduce((sum, c) => sum + (c.nanos ?? 0), 0);
  return {
    session_id: s.session_id,
    person: s.person,
    agent_harness: s.agent_harness,
    agent_name: s.agent_name,
    started_at: s.started_at,
    ended_at: s.ended_at,
    summary: s.summary,
    facts: s.facts as Session["facts"],
    signals: s.signals as Session["signals"],
    messages: s.messages.length,
    cost: dec(total),
    // The mock organization reports in US dollars.
    shown_cost: dec(total),
    count_errors: costs.filter((c) => c.label === "count_error").length,
    not_priced_models: [...new Set(s.messages.filter((_, i) => costs[i]?.label === "not_priced_yet").map((m) => (m.provider ? `${m.provider}/${m.model}` : m.model)))],
    contracts: [...new Set(s.messages.flatMap((m) => contractOf(db, s, m)?.key ?? []))],
    contract_by: [...new Set(s.messages.flatMap((m) => contractOf(db, s, m)?.by ?? []))],
    no_contract: s.messages.filter((m) => m.provider && !contractOf(db, s, m)).length,
    provider_unknown: s.messages.filter((m) => !m.provider).length,
    assigned_by: split.by,
    submitted: submittedOf(db, s),
    parts: split.parts.map((p) => {
      const tags = fullTags(db, p.tags, s.person);
      return { fraction: String(p.bp / 10_000), assigned: p.tags, tags: tags, label: labelOf(tags), amount: dec((total * p.bp) / 10_000) };
    }),
  };
}

/** One part of a flat contract's fee on one tag set (core: fees.rs). */
export interface FeePart {
  tags: Tags;
  nanos: number;
  /** The first day of the bill's range: a report counts it when its range holds this day. */
  on: string;
  /** The contract whose fee this is a part of. */
  contract: string;
  /** flat for a seat plan; metered for a metered bill's own fee, such as provisioned throughput. */
  kind: "flat" | "metered";
  /** usage, all_usage, fixed or unsplit (core: FeeSplitBy). */
  split: "usage" | "all_usage" | "fixed" | "unsplit";
  /** When spread by usage: the cost of the usage on its tag set. */
  base: number | null;
}

function isFullMonth(from: string, to: string): boolean {
  if (!from.endsWith("-01") || from.slice(0, 7) !== to.slice(0, 7)) return false;
  const next = new Date(Date.parse(to) + DAY).toISOString().slice(0, 10);
  return next.endsWith("-01");
}

/**
 * Every fixed fee (a flat contract's, or a metered bill's own such as
 * provisioned throughput) spread over the tag sets of its own messages in
 * its bill's range by their cost, over all messages in it when the contract
 * says so, or by the contract's fixed shares; with no usage it stays on the
 * contract alone. The parts add up to the fee.
 */
export function feeParts(db: Db): FeePart[] {
  const out: FeePart[] = [];
  const all = lines(db);
  for (const b of db.bills) {
    const contract = db.contracts.find((c) => c.key === b.contract);
    const kind = (contract?.kind ?? b.kind) === "flat" ? "flat" : "metered";
    if (b.currency !== "USD") continue;
    // A metered bill's own fee, such as provisioned throughput, is spread the same way (ADR 0043).
    const fee = kind === "metered" ? (b.fee ?? null) : (b.fee ?? (contract?.fee !== null && contract?.fee !== undefined && isFullMonth(b.from, b.to) ? contract.fee : null));
    if (!fee) continue;
    const weighted = new Map<string, { tags: Tags; weight: number }>();
    const split = contract?.fee_shares ? "fixed" : contract?.fee_follows_all_usage ? "all_usage" : "usage";
    if (contract?.fee_shares) {
      for (const [key, percent] of Object.entries(contract.fee_shares.percents)) {
        const tags = { ...closeTags(db, { [contract.fee_shares.by]: key }), contract: b.contract };
        weighted.set(JSON.stringify(tags), { tags, weight: percent });
      }
      // The share on no value: only the contract, on no client.
      const unassigned = contract.fee_shares.unassigned ?? 0;
      if (unassigned) weighted.set(JSON.stringify({ contract: b.contract }), { tags: { contract: b.contract }, weight: unassigned });
    } else {
      // Only the plan's own messages, unless it follows all usage; with none
      // the fee stays on the contract.
      // A provisioned fee only the messages of the models the bill names (ADR 0043).
      const named = new Set((b.fee_models ?? []).map((name) => name.toLowerCase()));
      const ofModel = (model: string) => kind === "flat" || named.has(model.toLowerCase());
      const own = all.filter((l) => l.day >= b.from && l.day <= b.to && l.nanos && (split === "all_usage" || l.contract?.key === b.contract) && ofModel(l.message.model));
      for (const l of own) {
        const tags = { ...l.tags, contract: b.contract };
        const id = JSON.stringify(Object.entries(tags).sort());
        weighted.set(id, { tags, weight: (weighted.get(id)?.weight ?? 0) + (l.nanos ?? 0) });
      }
    }
    const parts = [...weighted.values()];
    const total = parts.reduce((sum, p) => sum + p.weight, 0);
    if (!total) {
      out.push({ tags: { contract: b.contract }, nanos: fee, on: b.from, contract: b.contract, kind, split: "unsplit", base: null });
      continue;
    }
    let left = fee;
    parts.forEach((p, i) => {
      const nanos = i === parts.length - 1 ? left : Math.round((fee * p.weight) / total);
      left -= nanos;
      if (nanos) out.push({ tags: p.tags, nanos, on: b.from, contract: b.contract, kind, split, base: split === "fixed" ? null : p.weight });
    });
  }
  return out;
}

/** A tag set closed under its values' defaults, with no person. */
function closeTags(db: Db, tags: Tags): Tags {
  const out: Tags = { ...tags };
  for (let i = 0; i < 4; i += 1) {
    for (const [name, key] of Object.entries(out)) {
      const v = db.tagValues.find((t) => t.name === name && t.key === key) ?? db.attributeValues.find((a) => a.name === name && a.key === key);
      for (const [dn, dk] of Object.entries(v?.defaults ?? {})) if (!(dn in out)) out[dn] = dk;
    }
  }
  return out;
}
