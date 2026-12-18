import { expect, test } from "@playwright/test";
import { openFromMenu, showMarch, signIn } from "./helpers";

// Docs: Reading reports; Deviation and forecast. Reports open on this month.
// March by project: Shop 800
// and no project 150, adding up to 950; deviation of Shop −567.50.
test("an org manager reads cost and deviation for March", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Reports");
  await showMarch(page);
  const cost = page.getByRole("table", { name: "Cost report" });
  await expect(cost.locator("tr").filter({ hasText: "shop" }).getByText("$800.00").filter({ visible: true })).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "no project" }).getByText("$150.00").filter({ visible: true })).toBeVisible();
  await expect(cost.getByText("$950.00").filter({ visible: true })).toBeVisible();
  // 400 of it ran on the Claude Team plan, already paid by its fee.
  await expect(page.getByLabel("By kind of contract").getByText("$400.00")).toBeVisible();

  await page.getByLabel("Group by").selectOption("label");
  await expect(cost.locator("tr").filter({ hasText: "Direct" }).getByText("$700.00").filter({ visible: true })).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "Project work" }).getByText("$100.00").filter({ visible: true })).toBeVisible();

  await page.getByLabel("Group by").selectOption("contract");
  await expect(cost.locator("tr").filter({ hasText: "anthropic-api" }).first()).toBeVisible();

  // By model, a row names the model, with the provider that charged for it beneath.
  await page.getByLabel("Group by").selectOption("model");
  const gpt = cost.locator("tr").filter({ hasText: "gpt-5" });
  await expect(gpt.getByText("OpenAI", { exact: true }).filter({ visible: true })).toBeVisible();
  await expect(gpt.getByText("$300.00").filter({ visible: true })).toBeVisible();

  await page.getByLabel("Group by").selectOption("project");
  await page.getByRole("tab", { name: "Deviation" }).click();
  const deviation = page.getByRole("table", { name: "Deviation report" });
  const shop = deviation.locator("tr").filter({ hasText: "shop" });
  await expect(shop.getByText("$232.50").filter({ visible: true })).toBeVisible();
  await expect(shop.getByText("−$567.50").filter({ visible: true })).toBeVisible();

  await page.getByLabel("Group by").selectOption("person");
  await expect(deviation.locator("tr").filter({ hasText: "Mara Ortner" }).getByText("$139.50").filter({ visible: true })).toBeVisible();
});

test("an agent manager sees only her own cost", async ({ page }) => {
  await signIn(page, "mara");
  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("feature");
  const cost = page.getByRole("table", { name: "Cost report" });
  await expect(cost.locator("tr").filter({ hasText: "KD-1" }).getByText("$580.00").filter({ visible: true })).toBeVisible();
  await expect(cost.getByText("$700.00").filter({ visible: true })).toBeVisible();
  // The report is headed with what she may view, not the whole organization.
  await expect(page.getByRole("heading", { name: "Your own messages" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Whole organization" })).toHaveCount(0);
});

// Docs: Reading reports, seat plan fees; Bills, seat plans and clients.
// The Claude Team plan's fee of 200 follows its own messages: S1, Mara's
// 400 on KD-1, all for Acme, so Acme carries all of it and no client none.
// Fixed shares on the contract put all of it on Acme too. Following all
// usage, a chat-only plan's choice, spreads it over March's 950.
test("seat plan fees go to each client beside the cost", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("client");
  const cost = page.getByRole("table", { name: "Cost report" });
  await expect(cost.locator("tr").filter({ hasText: "acme" }).getByText("$200.00").filter({ visible: true })).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "No client (internal)" }).getByText("$0.00").filter({ visible: true }).first()).toBeVisible();
  await expect(page.getByLabel("Seat plan fees").getByText("$200.00").first()).toBeVisible();
  // The client's title beside its key, and cost and fees together, the
  // plan usage once, inside the fee: what to invoice, 800 - 350 + 200.
  const acmeRow = cost.locator("tr").filter({ hasText: "acme" });
  await expect(acmeRow.getByRole("cell").filter({ visible: true }).first()).toContainText("Acme");
  await expect(acmeRow.getByText("−$350.00").filter({ visible: true })).toBeVisible();
  await expect(acmeRow.getByText("$650.00").filter({ visible: true })).toBeVisible();
  // Beside the fee, what it was spread over.
  const plans = page.getByLabel("Fee per plan");
  await expect(plans.getByText(/spread over \$400\.00 of its own messages, sent by 1 person/)).toBeVisible();
  // The anthropic-api bill's 20 that no message explains is on no client.
  await expect(page.getByLabel("Billed, no message explains").getByText("$20.00")).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "No client (internal)" }).getByText("$20.00").filter({ visible: true })).toBeVisible();

  await openFromMenu(page, "Bills");
  const contracts = page.getByRole("table", { name: "Contracts" });
  const team = contracts.locator("tr").filter({ hasText: "Claude Team plan" });
  await expect(team.getByText("by its own messages").filter({ visible: true })).toBeVisible();
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: /^Fee of Claude Team plan/ });
  await dialog.getByRole("button", { name: "Fixed shares" }).click();
  // Shares may go by an attribute too, such as team, for seats shared by headcount.
  await dialog.getByLabel("Shares of").selectOption("team");
  await expect(dialog.getByLabel("Percent for web")).toBeVisible();
  await dialog.getByLabel("Shares of").selectOption("client");
  await dialog.getByLabel("Percent for acme").fill("60");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  // Shares are whole percents: a decimal is named, never read as 155.
  await dialog.getByLabel("Percent for acme").fill("15.5");
  await expect(dialog.getByRole("alert")).toContainText("15.5 is not one");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await dialog.getByLabel("Percent for acme").fill("100");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(team.getByText("Acme 100 %").filter({ visible: true })).toBeVisible();

  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("client");
  await expect(cost.locator("tr").filter({ hasText: "acme" }).getByText("$200.00").filter({ visible: true })).toBeVisible();
  await expect(plans.getByText("fixed shares by client, whatever the usage")).toBeVisible();

  await openFromMenu(page, "Bills");
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  await dialog.getByRole("button", { name: "All usage" }).click();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(team.getByText("by all usage").filter({ visible: true })).toBeVisible();

  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("client");
  await expect(plans.getByText(/spread over \$950\.00 of all usage, as set for a chat-only plan, sent by 2 people/)).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "No client (internal)" }).getByText("$0.00").filter({ visible: true })).toHaveCount(0);
});

// Docs: Bills, seat plans and clients. A plan's fee that rests on a thin
// base, usage under 5 % of it, is flagged on its check, in Contracts, in the
// Change dialog and on the report's fee line, pointing to All usage or Fixed
// shares. Here Claude Team's March bill is restated at 9000 on 400 of its
// own messages.
test("a seat fee on a thin base says so where it is set and read", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Add a bill" }).click();
  const add = page.getByRole("dialog", { name: "Add a bill" });
  await expect(add.getByRole("combobox", { name: /^Contract/ })).toHaveValue("claude-team");
  await add.getByLabel("First day").fill("2026-03-01");
  await add.getByLabel("Last day").fill("2026-03-31");
  await add.getByLabel("Plan fee").fill("9000");
  await add.getByRole("combobox", { name: /^Currency/ }).selectOption("USD");
  await add.getByRole("button", { name: "Add the bill" }).click();
  const check = page.getByRole("group", { name: /^Claude Team plan/ }).first();
  await expect(check.getByText(/is spread over reports' rows, such as clients or teams, by only \$400\.00 of this plan's own messages, under 5 % of the fee/)).toBeVisible();
  const contracts = page.getByRole("table", { name: "Contracts" });
  const team = contracts.locator("tr").filter({ hasText: "Claude Team plan" });
  await expect(team.getByText("thin base").filter({ visible: true })).toBeVisible();
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: /^Fee of Claude Team plan/ });
  await expect(dialog.getByText(/choose All usage or Fixed shares above/)).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();

  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("client");
  await expect(page.getByLabel("Fee per plan").getByText(/Thin base: the usage is under 5 % of the fee, so a few small runs decide which client pays it/)).toBeVisible();
  // The warning names the grouping in view, such as team.
  await page.getByLabel("Group by").selectOption("team");
  await expect(page.getByLabel("Fee per plan").getByText(/decide which team pays it/)).toBeVisible();
});

// Docs: Bills, seat plans and clients. On a plan already set to All usage,
// a thin base points to fixed shares, not back to All usage; and a month
// with no usage at all says so, not that the plan had no messages of its own.
test("an all-usage plan on a thin base or with no usage says what it lacked", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  const team = page.getByRole("table", { name: "Contracts" }).locator("tr").filter({ hasText: "Claude Team plan" });
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: /^Fee of Claude Team plan/ });
  await dialog.getByRole("button", { name: "All usage" }).click();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(team.getByText("by all usage").filter({ visible: true })).toBeVisible();
  for (const [from, to, fee] of [["2026-03-01", "2026-03-31", "30000"], ["2026-01-01", "2026-01-31", "200"]] as const) {
    await page.getByRole("button", { name: "Add a bill" }).click();
    const add = page.getByRole("dialog", { name: "Add a bill" });
    await add.getByLabel("First day").fill(from);
    await add.getByLabel("Last day").fill(to);
    await add.getByLabel("Plan fee").fill(fee);
    await add.getByRole("combobox", { name: /^Currency/ }).selectOption("USD");
    await add.getByRole("button", { name: "Add the bill" }).click();
    await expect(add).toHaveCount(0);
  }
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  await expect(dialog.getByText(/All usage still suits a chat-only plan; for a steadier split, such as by headcount, choose Fixed shares above/)).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();

  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("client");
  await expect(page.getByLabel("Fee per plan").getByText(/Thin base: all usage this month cost under 5 % of the fee/)).toBeVisible();
  await page.getByLabel("From").fill("2026-01-01");
  await page.getByLabel("To", { exact: true }).fill("2026-01-31");
  await expect(page.getByLabel("Fee per plan").getByText("no usage this month: unassigned, on no client")).toBeVisible();
  // Grouped by team, the unassigned fee is on no team, not on no client.
  await page.getByLabel("Group by").selectOption("team");
  await expect(page.getByLabel("Fee per plan").getByText("no usage this month: unassigned, on no team")).toBeVisible();
});

// Docs: Bills, seat plans and clients. Fixed shares need not all go to
// clients: 30 % of Claude Team's 200 stays on no client, as internal work.
test("a fixed share can stay internal, on no client", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Bills");
  const team = page.getByRole("table", { name: "Contracts" }).locator("tr").filter({ hasText: "Claude Team plan" });
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: /^Fee of Claude Team plan/ });
  await dialog.getByRole("button", { name: "Fixed shares" }).click();
  await dialog.getByLabel("Percent for acme").fill("70");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await dialog.getByLabel("Percent for no client").fill("30");
  await expect(dialog.getByText("100 %")).toBeVisible();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(team.getByText("Acme 70 %, No client (internal) 30 %").filter({ visible: true })).toBeVisible();

  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("client");
  const cost = page.getByRole("table", { name: "Cost report" });
  await expect(cost.locator("tr").filter({ hasText: "acme" }).getByText("$140.00").filter({ visible: true })).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "No client (internal)" }).getByText("$60.00").filter({ visible: true })).toBeVisible();

  // By project the shares by client divide nothing: the fee is on no
  // project, and the row and the plan's line say why (onboarding round 7).
  await page.getByLabel("Group by").selectOption("project");
  await expect(cost.locator("tr").filter({ hasText: "no project" }).getByText("with fees in fixed shares by client").filter({ visible: true })).toBeVisible();
  await expect(page.getByRole("list", { name: "Fee per plan" }).getByText(/group by client to see the shares/)).toBeVisible();
});

// Docs: Reading reports, what to invoice; Bills, provisioned throughput.
// The API bill restated as 100 of provisioned throughput and 270 on demand,
// with its model named: its 250 of messages ran on the capacity the fee
// paid for, so the contract's row counts them once and comes to its bill.
test("a provisioned model's messages count once in cost and fees", async ({ page }) => {
  await signIn(page, "nadia");
  const status = await page.evaluate(async () => {
    const json = { "Content-Type": "application/json" };
    const posted = await fetch("/api/v1/bills", { method: "POST", headers: json, body: JSON.stringify({ provider: "anthropic", contract: "anthropic-api", from: "2026-03-01", to: "2026-03-31", amount: "370.00", fee: "100.00", currency: "USD" }) });
    const bill = (await posted.json()) as { id: string };
    const named = await fetch(`/api/v1/bills/${bill.id}/fee-models`, { method: "PUT", headers: json, body: JSON.stringify({ models: ["claude-sonnet-4-5"] }) });
    return [posted.status, named.status];
  });
  expect(status).toEqual([201, 200]);
  await openFromMenu(page, "Reports");
  await showMarch(page);
  await page.getByLabel("Group by").selectOption("contract");
  const cost = page.getByRole("table", { name: "Cost report" });
  const api = cost.locator("tr").filter({ hasText: "anthropic-api" });
  await expect(api.getByText("−$250.00").filter({ visible: true })).toBeVisible();
  await expect(api.getByText("$370.00").filter({ visible: true })).toBeVisible();
});
