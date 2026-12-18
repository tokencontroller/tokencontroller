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
  await expect(cost.locator("tr").filter({ hasText: "Project overhead" }).getByText("$100.00").filter({ visible: true })).toBeVisible();

  await page.getByLabel("Group by").selectOption("contract");
  await expect(cost.locator("tr").filter({ hasText: "anthropic-api" }).first()).toBeVisible();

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
  await expect(cost.locator("tr").filter({ hasText: "no client" }).getByText("$0.00").filter({ visible: true })).toBeVisible();
  await expect(page.getByLabel("Seat plan fees").getByText("$200.00").first()).toBeVisible();
  // Beside the fee, what it was spread over.
  const plans = page.getByLabel("Fee per plan");
  await expect(plans.getByText(/spread over \$400\.00 of its own messages, sent by 1 person/)).toBeVisible();
  // The anthropic-api bill's 20 that no message explains is on no client.
  await expect(page.getByLabel("Billed, no message explains").getByText("$20.00")).toBeVisible();
  await expect(cost.locator("tr").filter({ hasText: "no client" }).getByText("$20.00").filter({ visible: true })).toBeVisible();

  await openFromMenu(page, "Bills");
  const contracts = page.getByRole("table", { name: "Contracts" });
  const team = contracts.locator("tr").filter({ hasText: "Claude Team plan" });
  await expect(team.getByText("by its own messages").filter({ visible: true })).toBeVisible();
  await team.getByRole("button", { name: "Change" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: /^Fee of Claude Team plan/ });
  await dialog.getByRole("button", { name: "Fixed shares" }).click();
  await dialog.getByLabel("Percent for acme").fill("60");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await dialog.getByLabel("Percent for acme").fill("100");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(team.getByText("acme 100 %").filter({ visible: true })).toBeVisible();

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
  await expect(cost.locator("tr").filter({ hasText: "no client" }).getByText("$0.00").filter({ visible: true })).toHaveCount(0);
});
