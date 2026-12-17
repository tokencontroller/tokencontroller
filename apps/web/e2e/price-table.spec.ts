import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: Price table. Managed rows are read-only; an org manager adds a row
// for a model the managed table lacks. Count errors and messages not priced yet are listed.
test("an org manager adds a price for a model not priced yet", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Price table");
  const missing = page.getByRole("table", { name: "Messages without a cost" });
  await expect(missing.getByText("anthropic/claude-nova-2").filter({ visible: true })).toBeVisible();
  await expect(missing.getByText("count error").filter({ visible: true })).toBeVisible();
  await page.getByRole("button", { name: "Add a row" }).click();
  await page.getByLabel("Model").fill("claude-nova-2");
  await page.getByLabel("Price per million").fill("3.00");
  await page.getByLabel("Valid from").fill("2026-01-01");
  await page.getByRole("button", { name: "Add the row" }).click();
  await expect(page.getByText("Row added")).toBeVisible();
  await page.getByRole("button", { name: "Add a row" }).click();
  await page.getByLabel("Token kind").fill("output");
  await page.getByLabel("Price per million").fill("15.00");
  await page.getByRole("button", { name: "Add the row" }).click();
  // Both prices sit on one row for the model.
  const row = page.getByRole("table", { name: "Price table" }).locator("tr").filter({ hasText: "claude-nova-2" });
  await expect(row.getByText("your row").filter({ visible: true })).toHaveCount(1);
  await expect(row.getByText("15.00").filter({ visible: true })).toBeVisible();
  await expect(missing.getByText("anthropic/claude-nova-2")).toHaveCount(0);
});

// Docs: Price table > Names a cloud gives a model. A message reports a name
// the table does not know, such as an inference profile or a deployment; an
// org manager prices it as the model it serves, which adds rows of their own
// with that model's prices.
test("an org manager prices a name as a model", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Price table");
  const missing = page.getByRole("table", { name: "Messages without a cost" });
  await missing.locator("tr").filter({ hasText: "anthropic/claude-nova-2" }).getByRole("button", { name: "Price as a model" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: "Price a name as a model" });
  await expect(dialog.getByLabel("Name the messages carry")).toHaveValue("claude-nova-2");
  await dialog.getByLabel("Priced as model").fill("claude-sonnet-4-5");
  await dialog.getByRole("button", { name: "Price the name" }).click();
  await expect(page.getByText("Name priced")).toBeVisible();
  await expect(missing.getByText("anthropic/claude-nova-2")).toHaveCount(0);
  const row = page.getByRole("table", { name: "Price table" }).locator("tr").filter({ hasText: "claude-nova-2" });
  await expect(row.getByText("your row").filter({ visible: true })).toHaveCount(1);
  await expect(row.getByText("50.00").filter({ visible: true })).toBeVisible();
});

// Docs: Price table > From Claude Code's managed settings. An org manager
// connects an Admin API key, picks the contract and the attribute that says
// who is in which group, and maps a group to a team. Imported rows show as
// imported; a row entered by hand wins and shows as a clash.
test("an org manager imports Claude Code's managed prices", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Price table");
  await page.getByRole("button", { name: "Connect Claude Code prices" }).click();
  const dialog = page.getByRole("dialog", { name: "Connect Claude Code prices" });
  await dialog.getByLabel("Admin API key").fill("sk-ant-api01-kestrel-7f3c");
  await dialog.getByLabel("Contract").selectOption("anthropic-api");
  await dialog.getByLabel("Who is in which group").selectOption("team");
  await dialog.getByRole("button", { name: "Connect" }).click();
  const groups = page.getByRole("table", { name: "Groups in Claude Code's managed settings" });
  await expect(groups.getByText("Everyone else").filter({ visible: true })).toBeVisible();
  await expect(groups.getByText("All Claude models × 0.85").filter({ visible: true })).toBeVisible();
  await groups.getByLabel("team for Group …DXQXNF").filter({ visible: true }).selectOption("web");
  await expect(groups.getByText("3 people today").filter({ visible: true })).toBeVisible();
  const table = page.getByRole("table", { name: "Price table" });
  await expect(table.getByText("team: web").first()).toBeVisible();
  await expect(table.getByText("imported").first()).toBeVisible();
});

// Docs: Price table > Where the table comes from. The built-in rows show
// without a search, and a provider narrows them.
test("the built-in rows show, filtered by provider", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Price table");
  const table = page.getByRole("table", { name: "Price table" });
  await expect(table.getByText("openai/gpt-5").filter({ visible: true })).toBeVisible();
  await page.getByRole("combobox", { name: "Provider" }).selectOption("anthropic");
  await expect(table.getByText("openai/gpt-5")).toHaveCount(0);
  await expect(table.getByText("anthropic/claude-sonnet-4-5").filter({ visible: true }).first()).toBeVisible();
});
