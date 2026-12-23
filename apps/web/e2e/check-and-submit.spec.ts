import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: CSV import. Usage no agent reports comes in from a file as one's
// own sessions: the preview names the row it cannot read and saves nothing,
// the fixed file is imported (onboarding rounds 3 to 9).
test("an agent manager imports usage from a CSV file", async ({ page }) => {
  await signIn(page, "mara");
  await openFromMenu(page, "Check and submit");
  await page.getByRole("button", { name: "Import CSV" }).click();
  const dialog = page.getByRole("dialog", { name: "Import usage from CSV" });
  const header = "agent_harness,provider,model,started_at,ended_at,tokens.input,tokens.output,summary";
  const good = "claude-code,anthropic,claude-sonnet-4-5,2026-04-08T09:12:00Z,2026-04-08T09:40:00Z,41200,6100,Imported from the old tool";
  await dialog.getByLabel("CSV file").setInputFiles({ name: "usage.csv", mimeType: "text/csv", buffer: Buffer.from([header, good, "claude-code,anthropic,claude-sonnet-4-5,yesterday,2026-04-08T09:40:00Z,1,1,Bad"].join("\n")) });
  await expect(dialog.getByText(/1 row ready to import\. 1 row has a problem/)).toBeVisible();
  await expect(dialog.getByRole("table", { name: "Rows with a problem" }).getByText(/started_at "yesterday" is not a date and time/).filter({ visible: true })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Import" })).toBeDisabled();
  await dialog.getByLabel("CSV file").setInputFiles({ name: "usage-fixed.csv", mimeType: "text/csv", buffer: Buffer.from([header, good].join("\n")) });
  await expect(dialog.getByText("1 row ready to import.")).toBeVisible();
  await dialog.getByRole("button", { name: "Import" }).click();
  await expect(page.getByText("1 message imported")).toBeVisible();
  await expect(page.getByRole("table", { name: "Sessions" }).getByText("Imported from the old tool").filter({ visible: true })).toBeVisible();
});

// Docs: Check and submit. Mara sees her sessions since her last submit and
// how each was split, puts the one no rule matched on a feature, remembers
// it as her rule, and submits.
test("an agent manager checks her sessions, fixes one and submits", async ({ page }) => {
  await signIn(page, "mara");
  await openFromMenu(page, "Check and submit");
  const table = page.getByRole("table", { name: "Sessions" });
  const label = table.locator("tr").filter({ hasText: "Returns portal: printable label" });
  await expect(label.getByText("no project").filter({ visible: true })).toBeVisible();
  await expect(label.getByText("not priced yet").filter({ visible: true })).toBeVisible();
  // The worked month's S2: 60 % KD-1, 40 % KD-2, submitted.
  await page.getByRole("button", { name: /^Submitted/ }).click();
  const s2 = table.locator("tr").filter({ hasText: "Shared payment component" });
  await expect(s2.getByText("60 %").filter({ visible: true })).toBeVisible();
  await expect(s2.getByText("$300.00").filter({ visible: true })).toBeVisible();
  await page.getByRole("button", { name: /^To check/ }).click();

  await page.getByRole("button", { name: "Split Returns portal: printable label" }).click();
  const dialog = page.getByRole("dialog", { name: "Split the session" });
  await dialog.getByLabel("Tag value 1").fill("KD-2");
  await dialog.getByRole("checkbox", { name: "Remember as my rule" }).click();
  await dialog.getByRole("button", { name: "Save split" }).click();
  await expect(page.getByText("Split saved")).toBeVisible();
  await expect(label.getByText("Direct").filter({ visible: true })).toBeVisible();

  // Approval is on in Kestrel Digital, so the page asks for the submit.
  await expect(page.getByText(/Your organization approves submissions/)).toBeVisible();
  await page.getByRole("button", { name: /^Submit 2 sessions/ }).click();
  await expect(page.getByText("Submitted", { exact: true })).toBeVisible();

  await openFromMenu(page, "Rules");
  await expect(page.getByRole("table", { name: "Your rules" }).getByText("branch returns-label is feature KD-2").filter({ visible: true })).toBeVisible();
});

// Docs: Check and submit. Messages under no contract are asked about once,
// per agent: Mara puts her Claude Code sessions on the Anthropic API and
// remembers it as her rule.
test("an agent manager answers which contract, once", async ({ page }) => {
  await signIn(page, "mara");
  await openFromMenu(page, "Check and submit");
  const table = page.getByRole("table", { name: "Sessions" });
  const label = table.locator("tr").filter({ hasText: "Returns portal: printable label" });
  await expect(label.getByText("no contract").filter({ visible: true })).toBeVisible();
  await page.getByLabel("Contract for Claude Code").selectOption("anthropic-api");
  await page.getByRole("button", { name: "Set", exact: true }).click();
  await expect(page.getByText("Claude Code: anthropic-api")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Which contract?" })).toHaveCount(0);
  await expect(label.getByText("anthropic-api").filter({ visible: true })).toBeVisible();

  await openFromMenu(page, "Rules");
  await expect(page.getByRole("table", { name: "Your rules" }).getByText("Claude Code is on anthropic-api").filter({ visible: true })).toBeVisible();
});

// Docs: Submit and approval. Messages count as they arrive; with approval
// off and nobody asking, submitting is optional and the page says so.
test("with approval off, submitting is optional", async ({ page }) => {
  await signIn(page, "nadia");
  const status = await page.evaluate(async () => (await fetch("/api/v1/organization", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ approval: false }) })).status);
  expect(status).toBe(200);
  await page.evaluate(async () => {
    await fetch("/api/v1/sign-out", { method: "POST" });
  });
  await signIn(page, "mara");
  await openFromMenu(page, "Check and submit");
  await expect(page.getByText(/Submitting is optional/)).toBeVisible();
  await expect(page.getByText(/Your organization approves submissions/)).toHaveCount(0);
});

// Docs: Check and submit. In an organization that reports in euros, the
// sessions' costs show in euros, as on the Overview (onboarding round 8).
test("sessions show in the organization's reporting currency", async ({ page }) => {
  await signIn(page, "nadia");
  await page.evaluate(async () => {
    await fetch("/api/v1/organization", { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ reporting_currency: "EUR" }) });
  });
  await page.reload();
  await openFromMenu(page, "Check and submit");
  await page.getByRole("checkbox", { name: "Everyone I may view" }).click();
  await page.getByRole("button", { name: /^Submitted/ }).click();
  const table = page.getByRole("table", { name: "Sessions" });
  // S2's 300 dollars at the mock's 1.25 dollars per euro.
  await expect(table.locator("tr").filter({ hasText: "Shared payment component" }).getByText("€240.00").filter({ visible: true })).toBeVisible();
  await expect(table.getByText(/\$/)).toHaveCount(0);
});
