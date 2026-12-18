import { describe, expect, it } from "vitest";
import type { Session } from "@/api/contract";
import { describeFilter } from "./format";
import { checkRows } from "./sessions";

function session(id: string, agent: string, cost: string, name: string | null = null): Session {
  return { session_id: id, agent_harness: agent, agent_name: name, cost, shown_cost: cost, summary: id, parts: [] } as unknown as Session;
}

describe("checkRows", () => {
  it("lists a few sessions of an agent one by one", () => {
    const rows = checkRows([session("a", "claude-code", "1.00"), session("b", "claude-code", "2.00")]);
    expect(rows.map((r) => r.kind)).toEqual(["session", "session"]);
  });

  it("puts an agent with many sessions on one line with their count and exact cost", () => {
    const bot = Array.from({ length: 100 }, (_, i) => session(`r${String(i)}`, "support-desk", "0.0049616", "support bot"));
    const rows = checkRows([session("mine", "claude-code", "3.10"), ...bot]);
    expect(rows).toEqual([
      { kind: "session", session: session("mine", "claude-code", "3.10") },
      { kind: "agent", agent: "support bot", sessions: 100, cost: "0.50" },
    ]);
  });
});

describe("checkRows in a euro organization", () => {
  it("adds up the cost shown in the reporting currency", () => {
    const bot = Array.from({ length: 4 }, (_, i) => ({ ...session(`r${String(i)}`, "support-desk", "1.25", "support bot"), shown_cost: "1.00" }));
    expect(checkRows(bot, "EUR")).toEqual([{ kind: "agent", agent: "support bot", sessions: 4, cost: "4.00" }]);
  });
});

describe("describeFilter", () => {
  it("names the cost report's agent filters as people read them", () => {
    expect(describeFilter({ agent_harness: "support-bot", client: "acme" })).toBe("agent harness: support-bot and client: acme");
    expect(describeFilter({})).toBe("Whole organization");
  });
});
