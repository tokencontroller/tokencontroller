import { expect, test } from "vitest";
import { describeProblem, parseBills, parseCloudExport, readBillCsv } from "./bill-csv";

// Mirrors apps/server/src/integrations/bills/csv: the same reading, the same
// words for the first problem found.

test("reads bills in the bill schema's columns, commas or semicolons", () => {
  const commas = parseBills("provider,from,to,amount,currency,exchange_rate\nanthropic,2026-03-01,2026-03-31,1000.00,usd,\nbedrock,2026-03-01,2026-03-31,\"1,234.56\",USD,0.9214\n");
  expect(commas.problem).toBeNull();
  expect(commas.bills).toEqual([
    { provider: "anthropic", from: "2026-03-01", to: "2026-03-31", amount: 1000e9, currency: "USD", exchange_rate: null, lines: 0, contract: null, contract_kind: null, fee: null, extra_usage: null },
    { provider: "bedrock", from: "2026-03-01", to: "2026-03-31", amount: 1234.56e9, currency: "USD", exchange_rate: "0.9214", lines: 0, contract: null, contract_kind: null, fee: null, extra_usage: null },
  ]);
  const semicolons = parseBills("\uFEFFprovider;from;to;amount;currency\nopenai;2026-03-01;2026-03-31;1.234,50;EUR\n");
  expect(semicolons.bills[0]?.amount).toBe(1234.5e9);
  expect(semicolons.bills[0]?.currency).toBe("EUR");
});

test("names the first problem with its row and column", () => {
  const bad = parseBills("provider,from,to,amount,currency\nanthropic,2026-03-01,2026-03-31,abc,USD\n");
  expect(bad.problem).toEqual({ row: 2, column: "amount", message: '"abc" is not an amount. Write a plain number such as 1234.56.' });
  expect(bad.problem && describeProblem(bad.problem)).toBe('Row 2, column amount: "abc" is not an amount. Write a plain number such as 1234.56.');
  expect(parseBills("").problem?.message).toMatch(/^The file is empty/);
  expect(parseBills("provider,from,to,amount,currency\n").problem?.message).toMatch(/header but no bills/);
  expect(parseBills("provider,from,amount,currency\na,2026-03-01,1,USD\n").problem?.message).toBe("The header has no to column. A bill needs the columns provider, from, to, amount and currency, and optionally exchange_rate, contract, contract_kind, fee and extra_usage.");
  expect(parseBills("provider,from,to,amount,currency,note\n").problem?.message).toMatch(/not part of the bill schema/);
  expect(parseBills("provider,from,to,amount,currency\na,2026-03-31,2026-03-01,1,USD\n").problem).toEqual({ row: 2, column: "to", message: "The bill ends on 2026-03-01, before it starts on 2026-03-31." });
  const twice = parseBills("provider,from,to,amount,currency\na,2026-03-01,2026-03-31,1,USD\na,2026-03-01,2026-03-31,2,USD\n");
  expect(twice.problem).toEqual({ row: 3, column: null, message: "This is a second bill for a from 2026-03-01 to 2026-03-31; row 2 already is one. Give each bill once per provider, contract and range." });
});

test("reads a bill's contract, its kind, and a flat contract's fee and extra usage", () => {
  const read = parseBills("provider,contract,contract_kind,from,to,amount,currency,fee,extra_usage\nanthropic,claude-team,flat,2026-03-01,2026-03-31,250.00,USD,200.00,50.00\nanthropic,anthropic-api,metered,2026-03-01,2026-03-31,270.00,USD,,\n");
  expect(read.problem).toBeNull();
  expect(read.bills.map((b) => [b.contract, b.contract_kind, b.fee, b.extra_usage])).toEqual([
    ["claude-team", "flat", 200e9, 50e9],
    ["anthropic-api", "metered", null, null],
  ]);
  expect(parseBills("provider,contract,from,to,amount,currency,fee\na,x,2026-03-01,2026-03-31,1,USD,abc\n").problem).toEqual({ row: 2, column: "fee", message: '"abc" is not an amount. Write a plain number such as 20.00, or leave it empty.' });
});

test("sums a cloud's export into one month's bill", () => {
  const report = [
    "line_item_usage_start_date,line_item_line_item_type,line_item_product_code,line_item_unblended_cost,line_item_currency_code",
    "2026-03-02T00:00:00Z,Usage,AmazonBedrock,100.25,USD",
    "2026-03-15T00:00:00Z,Usage,AmazonBedrock,399.75,USD",
    "2026-03-31T00:00:00Z,Tax,AmazonBedrock,50.00,USD",
    "2026-04-01T00:00:00Z,Usage,AmazonBedrock,10.00,USD",
  ].join("\n");
  const read = parseCloudExport("bedrock", report, "2026-03");
  expect(read.problem).toBeNull();
  expect(read.bills).toEqual([{ provider: "aws_bedrock", from: "2026-03-01", to: "2026-03-31", amount: 500e9, currency: "USD", exchange_rate: null, lines: 2, contract: null, contract_kind: null, fee: null, extra_usage: null }]);
  expect(parseCloudExport("bedrock", report, "2026-05").problem?.message).toMatch(/^No row of this export is Amazon Bedrock cost in 2026-05/);
  expect(parseCloudExport("vertex", report, "2026-03").problem?.message).toMatch(/^This is not a Google Cloud billing export for Agent Platform \(Vertex AI\)/);
  expect(readBillCsv(report, "bedrock", null).problem?.message).toBe("Give the month the export is the bill for, such as 2026-03.");
});

test("provisioned throughput in a cloud's export is the bill's fee", () => {
  const report = [
    "line_item_usage_start_date,line_item_line_item_type,line_item_product_code,line_item_usage_type,line_item_unblended_cost,line_item_currency_code",
    "2026-11-01T00:00:00Z,Usage,AmazonBedrock,EUC1-Claude4.5Sonnet-input-tokens,33.00,USD",
    "2026-11-01T00:00:00Z,Usage,AmazonBedrock,EUC1-ProvisionedThroughput-Claude4.5Sonnet-ModelUnits,950.40,USD",
  ].join("\n");
  const read = parseCloudExport("bedrock", report, "2026-11");
  expect(read.bills.map((b) => [b.amount, b.fee, b.extra_usage, b.contract_kind])).toEqual([[983.4e9, 950.4e9, 33e9, null]]);
});

test("reads the Anthropic Console's cost export as it is, in US dollars", () => {
  const exported = [
    "usage_date_utc,model,workspace,api_key,usage_type,context_window,token_type,cost_usd,list_price_usd,cost_type,inference_geo,speed,api_key_id,api_key_status",
    "2026-10-31,Claude Sonnet 4.5,Default,ci-key,standard,0-200k,output_tokens,4.00,4.00,tokens,global,standard,apikey_01AaBbCc,active",
    "2026-11-02,Claude Sonnet 4.5,Default,ci-key,standard,0-200k,input_tokens_no_cache,1.25,1.25,tokens,global,standard,apikey_01AaBbCc,active",
    "2026-11-02,Claude Haiku 4.5,Client work,app-key,batch,0-200k,output_tokens,0.85,1.70,tokens,global,standard,apikey_01DdEeFf,active",
    "2026-11-15,,Default,ci-key,,,,0.50,0.50,web_search,global,,apikey_01AaBbCc,active",
  ].join("\n");
  const read = readBillCsv(exported, "anthropic_console", "2026-11");
  expect(read.problem).toBeNull();
  expect(read.bills).toEqual([{ provider: "anthropic", from: "2026-11-01", to: "2026-11-30", amount: 2.6e9, currency: "USD", exchange_rate: null, lines: 3, contract: null, contract_kind: null, fee: null, extra_usage: null }]);
  // A download split by kind of cost, ending on a total row.
  const split = readBillCsv("usage_date_utc,model,billed_usd_token,token_count,billed_usd_web_search\n2026-11-13,Claude Opus 4.7,0.0846,\"11,538\",0\n2026-11-13,--,0,0,0.01\nTotal,,0.0846,\"11,538\",0.01\n", "anthropic_console", "2026-11");
  expect(split.bills[0]?.amount).toBe(0.0946e9);
  expect(readBillCsv("usage_date_utc,model_version,usage_output_tokens\n2026-11-13,claude-opus-4-7,10\n", "anthropic_console", "2026-11").problem?.message).toMatch(/^This is the Anthropic Console's usage export/);
  expect(parseBills(exported).problem?.message).toMatch(/If this is the Anthropic Console's cost export, choose that kind of file/);
});
