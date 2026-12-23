import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: Bills and reconciliation. Each March bill is checked under its
// contract: anthropic-api 270 against messages 250, 20 that no message
// explains; claude-team a fee of 200 and extra usage of 50, the plan covered
// 350. A bill below its messages is flagged.
test("an org manager reads the checks and adds a bill by hand", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  const api = page.getByRole("group", { name: /^Anthropic API/ });
  await expect(api.getByText("$270.00")).toBeVisible();
  await expect(api.getByText("$250.00")).toBeVisible();
  await expect(api.getByText("$20.00")).toBeVisible();
  // The 20 no message explains is normal on an API account: no badge, and
  // the lines beside the check stay away at 0.00.
  await expect(api.getByText("gap", { exact: true })).toHaveCount(0);
  await expect(api.getByText("messages with no contract")).toHaveCount(0);
  await expect(api.getByText("Same provider, no contract")).toHaveCount(0);
  const team = page.getByRole("group", { name: /^Claude Team plan/ });
  await expect(team.getByText("flat", { exact: true })).toBeVisible();
  await expect(team.getByText("$350.00")).toBeVisible();
  await expect(page.getByRole("group", { name: /^openai-api/ }).getByText("Placed here by default")).toBeVisible();
  const contracts = page.getByRole("table", { name: "Contracts" });
  await expect(contracts.getByText("Claude Team plan").filter({ visible: true })).toBeVisible();

  await page.getByRole("button", { name: "Add a bill" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a bill" });
  await dialog.getByLabel("Pay as you go").check();
  // Anthropic's only pay-as-you-go contract is picked for it.
  await expect(dialog.getByRole("combobox", { name: /^Contract/ })).toHaveValue("anthropic-api");
  await dialog.getByLabel("First day").fill("2026-03-01");
  await dialog.getByLabel("Last day").fill("2026-03-31");
  await dialog.getByLabel("Amount").fill("200");
  await dialog.getByRole("combobox", { name: /^Currency/ }).selectOption("USD");
  await dialog.getByRole("button", { name: "Add the bill" }).click();
  await expect(api.getByText("a message is wrong")).toBeVisible();
});

// Docs: Bills and reconciliation. Without Tom's hand assignment, his S4
// (150) has no contract and stands beside both Anthropic checks; one click
// puts it on the API bill's contract, and the API check then holds 250.
test("messages with no contract go on a bill's contract in one click", async ({ page }) => {
  await signIn(page, "nadia");
  const reversed = await page.evaluate(async () => (await fetch("/api/v1/reversals", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ event_id: "con_seed_s4" }) })).status);
  expect(reversed).toBe(201);
  await page.reload();
  await openFromMenu(page, "Bills");
  const api = page.getByRole("group", { name: /^Anthropic API/ });
  await expect(api.getByText("Same provider, no contract").locator("../..")).toContainText("$150.00");
  await expect(api.getByText("messages with no contract")).toBeVisible();
  // The seat plan's card shows the same line, but a seat plan never pays for API-key usage: no button there.
  await expect(page.getByRole("group", { name: /^Claude Team plan/ }).getByRole("button", { name: /^Put these on/ })).toHaveCount(0);
  await api.getByRole("button", { name: "Put these on Anthropic API" }).click();
  await expect(api.getByRole("button", { name: "Put these on Anthropic API" })).toHaveCount(0);
  await expect(api.getByText("Same provider, no contract")).toHaveCount(0);
  await expect(api.getByText("messages with no contract")).toHaveCount(0);
  // 100 of the review bot's and S4's 150.
  await expect(api.getByText("$250.00").first()).toBeVisible();
});

// Docs: Bills, by hand. A seat plan typed in, in euros, under a new contract
// named in plain words: its check shows at once, in the organization's
// reporting currency (US dollars here) with the bill as invoiced beside it,
// and the contract shows the fee of its bill.
test("a seat plan typed in shows under the checks with its fee", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Add a bill" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a bill" });
  await expect(dialog.getByLabel("Seat plan or subscription")).toBeChecked();
  await dialog.getByRole("combobox", { name: /^Provider/ }).selectOption("openai");
  await expect(dialog.getByRole("combobox", { name: /^Contract/ })).toHaveValue("__new");
  await dialog.getByLabel("Name of the new contract").fill("ChatGPT Business");
  await expect(dialog.getByText("Saved as chatgpt-business")).toBeVisible();
  await dialog.getByLabel("First day").fill("2026-03-01");
  await dialog.getByLabel("Last day").fill("2026-03-31");
  await dialog.getByLabel("Plan fee").fill("180");
  await dialog.getByRole("combobox", { name: /^Currency/ }).selectOption("EUR");
  await dialog.getByRole("button", { name: "Add the bill" }).click();
  // The name as typed is the contract's title; its key is made from it.
  const check = page.getByRole("group", { name: /^ChatGPT Business/ });
  // 180 euros at the mock's 1.25 dollars per euro.
  await expect(check.getByText("$225.00").first()).toBeVisible();
  await expect(check.getByText("Invoiced")).toContainText("€180.00");
  // No message yet: nothing is covered, so no green badge.
  await expect(check.getByText("no usage yet")).toBeVisible();
  await expect(check.getByText("covered", { exact: true })).toHaveCount(0);
  const contracts = page.getByRole("table", { name: "Contracts" });
  await expect(contracts.locator("tr").filter({ hasText: "chatgpt-business" }).getByText("€180.00").filter({ visible: true })).toBeVisible();
});

// A bill whose currency has no exchange rate yet still stands among the checks.
test("a bill without an exchange rate waits among the checks", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Upload CSV" }).click();
  const dialog = page.getByRole("dialog", { name: "Upload a CSV bill" });
  await dialog.getByLabel("CSV file").setInputFiles({ name: "bills.csv", mimeType: "text/csv", buffer: Buffer.from("provider,from,to,amount,currency\ncursor,2026-03-01,2026-03-31,9000,JPY\n") });
  await dialog.getByRole("button", { name: "Upload the bill" }).click();
  const waiting = page.getByRole("group", { name: /^cursor/ });
  await expect(waiting.getByText("not checked yet")).toBeVisible();
  await expect(waiting.getByText("¥9,000").first()).toBeVisible();
});

// Docs: Bills and reconciliation > CSV. The upload shows what it read before
// anything is saved; a file with a problem saves nothing.
test("an org manager uploads a CSV bill and sees what it holds first", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Upload CSV" }).click();
  const dialog = page.getByRole("dialog", { name: "Upload a CSV bill" });
  const file = (name: string, text: string) => ({ name, mimeType: "text/csv", buffer: Buffer.from(text) });

  // A problem names its row and column, and the upload button stays off.
  await dialog.getByLabel("CSV file").setInputFiles(file("bad.csv", "provider,from,to,amount,currency\nbedrock,2026-03-01,2026-03-31,abc,USD\n"));
  await expect(dialog.getByRole("alert")).toContainText("Row 2, column amount");
  await expect(dialog.getByRole("alert")).toContainText("Nothing was saved");
  await expect(dialog.getByRole("button", { name: /^Upload the bill|^Upload \d+ bills/ })).toBeDisabled();

  // A good file: one new bill, one that is already stored with the same figures.
  await dialog.getByLabel("CSV file").setInputFiles(file("bills.csv", "provider,from,to,amount,currency\nbedrock,2026-03-01,2026-03-31,500.00,USD\nanthropic,2026-03-01,2026-03-31,270.00,USD\n"));
  const holds = dialog.getByRole("table", { name: "What the file holds" });
  await expect(holds.getByText("$500.00").filter({ visible: true })).toBeVisible();
  await expect(holds.getByText("new bill").filter({ visible: true })).toBeVisible();
  await expect(holds.getByText("same figures, nothing changes").filter({ visible: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Upload 2 bills" }).click();
  // In plain words: one added, one already there (onboarding round 8).
  await expect(page.getByText("1 added, 1 already there with the same figures, nothing changed.")).toBeVisible();

  // The bill is checked under a new contract: no bedrock message explains it.
  const bedrock = page.getByRole("group", { name: /^bedrock/ });
  await expect(bedrock.getByText("$500.00").first()).toBeVisible();
  await expect(bedrock.getByText("$0.00").first()).toBeVisible();
});

test("a cloud's own cost export is one month's bill", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Upload CSV" }).click();
  const dialog = page.getByRole("dialog", { name: "Upload a CSV bill" });
  await dialog.getByLabel("The file is").selectOption("bedrock");
  await dialog.getByLabel("Month the export bills").fill("2026-03");
  const report = [
    "line_item_usage_start_date,line_item_line_item_type,line_item_product_code,line_item_unblended_cost,line_item_currency_code",
    "2026-03-02T00:00:00Z,Usage,AmazonBedrock,100.25,USD",
    "2026-03-15T00:00:00Z,Usage,AmazonBedrock,399.75,USD",
    "2026-03-31T00:00:00Z,Tax,AmazonBedrock,50.00,USD",
  ].join("\n");
  await dialog.getByLabel("CSV file").setInputFiles({ name: "cur.csv", mimeType: "text/csv", buffer: Buffer.from(report) });
  const holds = dialog.getByRole("table", { name: "What the file holds" });
  await expect(holds.getByText("aws_bedrock-api").filter({ visible: true })).toBeVisible();
  await expect(holds.getByText("$500.00").filter({ visible: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Upload the bill" }).click();
  await expect(page.getByRole("group", { name: /^aws_bedrock/ })).toBeVisible();
});

// Docs: Bills and reconciliation > The Anthropic Console's cost export. The
// file the Console's Cost page downloads, uploaded as it is, is the API
// contract's bill for the month; compared with what is there, it replaces
// March's 270 (onboarding round 9).
test("the Anthropic Console's cost export is the API contract's bill", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Upload CSV" }).click();
  const dialog = page.getByRole("dialog", { name: "Upload a CSV bill" });
  await dialog.getByLabel("The file is").selectOption("anthropic_console");
  await dialog.getByLabel("Month the export bills").fill("2026-03");
  const exported = [
    "usage_date_utc,model,workspace,api_key,usage_type,context_window,token_type,cost_usd,list_price_usd,cost_type,inference_geo,speed,api_key_id,api_key_status",
    "2026-02-28,Claude Sonnet 4.5,Default,ci-key,standard,0-200k,output_tokens,4.00,4.00,tokens,global,standard,apikey_01AaBbCc,active",
    "2026-03-02,Claude Sonnet 4.5,Default,ci-key,standard,0-200k,input_tokens_no_cache,180.25,180.25,tokens,global,standard,apikey_01AaBbCc,active",
    "2026-03-02,Claude Sonnet 4.5,Default,ci-key,standard,0-200k,output_tokens,100.00,100.00,tokens,global,standard,apikey_01AaBbCc,active",
    "2026-03-15,,Default,ci-key,,,,2.25,2.25,web_search,global,,apikey_01AaBbCc,active",
  ].join("\n");
  await dialog.getByLabel("CSV file").setInputFiles({ name: "claude_api_cost.csv", mimeType: "text/csv", buffer: Buffer.from(exported) });
  const holds = dialog.getByRole("table", { name: "What the file holds" });
  await expect(holds.getByText("anthropic-api").filter({ visible: true })).toBeVisible();
  await expect(holds.getByText("$282.50").filter({ visible: true })).toBeVisible();
  await expect(holds.getByText("replaces").filter({ visible: true })).toBeVisible();
  await expect(holds.getByText("$270.00").filter({ visible: true })).toBeVisible();
  await dialog.getByRole("button", { name: "Upload the bill" }).click();
  await expect(page.getByRole("group", { name: /^Anthropic API|^anthropic-api/ }).getByText("$282.50").first()).toBeVisible();
});

// Docs: Bills, Provisioned throughput. The API bill restated with 100 of
// provisioned throughput: until the provisioned model is named, the fixed
// fee goes to no one; named, it follows that model's messages, 250 in March.
test("a provisioned fee goes to the messages of the models named on the bill", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.evaluate(async () => {
    await fetch("/api/v1/bills", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ provider: "anthropic", contract: "anthropic-api", from: "2026-03-01", to: "2026-03-31", amount: "370.00", fee: "100.00", currency: "USD" }),
    });
  });
  await page.reload();
  const api = page.getByRole("group", { name: /^Anthropic API/ });
  await expect(api.getByText("metered + fixed fee")).toBeVisible();
  await expect(api.getByText("Fixed fee goes to no one in reports until you name the provisioned models or deployments.")).toBeVisible();
  await api.getByRole("button", { name: "Name models" }).click();
  const dialog = page.getByRole("dialog", { name: "Provisioned models" });
  await dialog.getByLabel("Models or deployments, one per line").fill("claude-sonnet-4-5");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(api.getByText("claude-sonnet-4-5")).toBeVisible();
  await expect(api.getByRole("button", { name: "Change" })).toBeVisible();
});

// Docs: Bills, Provisioned throughput; Names a cloud gives a model. A named
// model's messages with no contract, as when Codex on an Azure deployment
// names no provider, are out of the fee's reach: the card says so and adds
// the rule that puts them on the bill's contract once the manager confirms.
test("a named model's messages with no contract get the bill's contract by a suggested rule", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.evaluate(async () => {
    const answer = await fetch("/api/v1/bills", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ provider: "anthropic", contract: "anthropic-api", from: "2026-04-01", to: "2026-04-30", amount: "150.00", fee: "100.00", currency: "USD" }),
    });
    const bill = (await answer.json()) as { id: string };
    await fetch(`/api/v1/bills/${bill.id}/fee-models`, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify({ models: ["claude-sonnet-4-5"] }) });
  });
  await page.reload();
  const april = page.getByRole("group", { name: /^Anthropic API 1 Apr/ });
  await expect(april.getByText(/3 messages of claude-sonnet-4-5 .* have no contract/)).toBeVisible();
  await april.getByRole("button", { name: "Put them on Anthropic API" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a contract rule" });
  await expect(dialog.getByText("anthropic-api")).toBeVisible();
  await dialog.getByRole("button", { name: "Add the rule" }).click();
  await expect(april.getByText(/have no contract/)).toHaveCount(0);
  await openFromMenu(page, "Rules");
  await expect(page.getByText("model is claude-sonnet-4-5")).toBeVisible();
});

// Docs: Bills, Reconciliation. While the rate to the reporting currency is
// missing, a check is shown in US dollars and says so.
test("a check without a rate to the reporting currency says it is in US dollars", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.evaluate(async () => {
    await fetch("/api/v1/organization", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ reporting_currency: "SEK" }) });
  });
  await page.reload();
  const api = page.getByRole("group", { name: /^Anthropic API/ });
  await expect(api.getByText("$270.00")).toBeVisible();
  await expect(api.getByText(/Shown in USD: no USD to SEK rate for/)).toBeVisible();
});

// Docs: Bills, by hand. The same bill typed in twice changes nothing, and
// the page says it was already there (onboarding round 8).
test("the same bill typed in twice says it was already there", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  const addIt = async () => {
    await page.getByRole("button", { name: "Add a bill" }).click();
    const dialog = page.getByRole("dialog", { name: "Add a bill" });
    await dialog.getByRole("combobox", { name: /^Provider/ }).selectOption("anthropic");
    await dialog.getByRole("combobox", { name: /^Contract/ }).selectOption("claude-team");
    await dialog.getByLabel("First day").fill("2026-04-01");
    await dialog.getByLabel("Last day").fill("2026-04-30");
    await dialog.getByLabel("Plan fee").fill("200");
    await dialog.getByRole("combobox", { name: /^Currency/ }).selectOption("USD");
    await dialog.getByRole("button", { name: "Add the bill" }).click();
  };
  await addIt();
  await expect(page.getByText("Bill added")).toBeVisible();
  await addIt();
  await expect(page.getByText("This bill was already there")).toBeVisible();
  await expect(page.getByText(/same figures, nothing changed/)).toBeVisible();
});
