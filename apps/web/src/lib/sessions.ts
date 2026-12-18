import type { Session } from "@/api/contract";
import { fromDecimal, sum, toWireDecimal } from "@/lib/money";

/** More sessions than this of one agent are one line in the list to check. */
const AGENT_SESSIONS_SHOWN = 3;

type CheckRow = { kind: "session"; session: Session } | { kind: "agent"; agent: string; sessions: number; cost: string };

/**
 * The sessions to check as the overview lists them: an agent that ran many
 * sessions, such as a support bot reporting each call, is one line with its
 * count and cost, so a person's own sessions are not lost among them. Costs
 * are each session's `shown_cost`, in the list's `shown_currency`.
 */
export function checkRows(sessions: Session[], currency = "USD"): CheckRow[] {
  const byAgent = new Map<string, Session[]>();
  for (const session of sessions) {
    const agent = session.agent_name ?? session.agent_harness;
    byAgent.set(agent, [...(byAgent.get(agent) ?? []), session]);
  }
  const rows: CheckRow[] = [];
  const seen = new Set<string>();
  for (const session of sessions) {
    const agent = session.agent_name ?? session.agent_harness;
    const all = byAgent.get(agent) ?? [];
    if (all.length <= AGENT_SESSIONS_SHOWN) {
      rows.push({ kind: "session", session });
    } else if (!seen.has(agent)) {
      seen.add(agent);
      const cost = sum(all.map((s) => fromDecimal(s.shown_cost, currency)), currency);
      rows.push({ kind: "agent", agent, sessions: all.length, cost: toWireDecimal(cost) });
    }
  }
  return rows;
}
