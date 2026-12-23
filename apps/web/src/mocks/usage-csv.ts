// The mock's reading of a usage CSV file (token entries), mirroring the
// service (apps/server/src/ingest/csv_import.rs): one message per row, the
// columns of the token entry schema with a dot for nested fields, and the
// problem in each row it cannot read, in the service's words.

import { parseCsv } from "@/lib/csv";
import type { MockMessage, MockSession, Tokens } from "./seed";

export interface UsageRow {
  /** The line in the file, the header being line 1. */
  line: number;
  problem: string | null;
  session_id: string | null;
  message_id: string | null;
  agent_harness: string;
  agent_name: string | null;
  started_at: string;
  ended_at: string;
  summary: string;
  provider: string;
  model: string;
  tokens: Tokens | null;
  tags: Record<string, string>;
}

const REQUIRED = ["agent_harness", "model", "started_at", "ended_at"];
const FIELDS = new Set([...REQUIRED, "agent_name", "provider", "summary", "feature", "session_id", "message_id", "fraction", "cost", "currency", "label", "status", "assigned_by"]);
const isTime = (text: string) => /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:\d{2})$/.test(text) && !Number.isNaN(Date.parse(text));

/** The rows of a usage file, or the problem with the file as a whole. */
export function readUsageCsv(text: string): { rows: UsageRow[]; problem: null } | { rows: []; problem: string } {
  const plain = text.replace(/^\uFEFF/, "");
  const firstLine = plain.split(/\r?\n/)[0] ?? "";
  const separator = (firstLine.match(/;/g)?.length ?? 0) > (firstLine.match(/,/g)?.length ?? 0) ? ";" : ",";
  const all = parseCsv(plain, separator).map((r) => r.map((c) => c.trim()));
  const header = all[0];
  if (!header?.some((c) => c !== "")) return { rows: [], problem: "the file is empty" };
  for (const column of header) {
    if (!FIELDS.has(column) && !/^(tokens|signals|tags)\.[a-z0-9_.-]+$/.test(column)) return { rows: [], problem: `column ${JSON.stringify(column)} is not a field of the token entry schema; tags, other token kinds and other signals go in columns named tags.<name>, tokens.<kind> and signals.<name>` };
  }
  for (const column of REQUIRED) if (!header.includes(column)) return { rows: [], problem: `the header has no ${column} column` };
  const rows: UsageRow[] = [];
  for (const [index, cells] of all.slice(1).entries()) {
    if (cells.every((c) => c === "")) continue;
    const at = (column: string) => cells[header.indexOf(column)] ?? "";
    const row: UsageRow = { line: index + 2, problem: null, session_id: at("session_id") || null, message_id: at("message_id") || null, agent_harness: at("agent_harness"), agent_name: at("agent_name") || null, started_at: at("started_at"), ended_at: at("ended_at"), summary: at("summary"), provider: at("provider"), model: at("model"), tokens: null, tags: {} };
    const empty = REQUIRED.find((column) => at(column) === "");
    const badTime = ["started_at", "ended_at"].find((column) => at(column) !== "" && !isTime(at(column)));
    const tokens: Tokens = { input: 0, output: 0, cache_read: 0, cache_write: 0 };
    let counted = false;
    let badCount: string | null = null;
    for (const column of header.filter((c) => c.startsWith("tokens."))) {
      const value = at(column);
      if (value === "") continue;
      if (!/^\d+$/.test(value)) {
        badCount ??= `${column} ${JSON.stringify(value)} is not a whole number of tokens`;
        continue;
      }
      tokens[column.slice("tokens.".length)] = Number(value);
      counted = true;
    }
    if (empty) row.problem = `${empty} is empty`;
    else if (badTime) row.problem = `${badTime} ${JSON.stringify(at(badTime))} is not a date and time such as 2026-09-18T09:12:00Z`;
    else if (badCount) row.problem = badCount;
    row.tokens = counted ? tokens : null;
    if (at("feature")) row.tags.feature = at("feature");
    for (const column of header.filter((c) => c.startsWith("tags."))) if (at(column)) row.tags[column.slice("tags.".length)] = at(column);
    rows.push(row);
  }
  return { rows, problem: null };
}

/** The rows as sessions of `person`: rows with one session_id are one session, any other row a session of its own. */
export function usageSessions(rows: UsageRow[], person: string, newId: () => string): MockSession[] {
  const sessions = new Map<string, MockSession>();
  for (const row of rows) {
    const key = row.session_id ?? newId();
    const message: MockMessage = { message_id: row.message_id ?? `${key}-${String(row.line)}`, at: row.ended_at, provider: row.provider, model: row.model, tokens: row.tokens };
    const known = sessions.get(key);
    if (known) {
      known.messages.push(message);
      if (row.started_at < known.started_at) known.started_at = row.started_at;
      if (row.ended_at > known.ended_at) known.ended_at = row.ended_at;
      continue;
    }
    sessions.set(key, { session_id: key, person, agent_harness: row.agent_harness, agent_name: row.agent_name, started_at: row.started_at, ended_at: row.ended_at, summary: row.summary, signals: {}, facts: {}, messages: [message], ruleTags: row.tags });
  }
  return [...sessions.values()];
}
