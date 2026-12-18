import { expect, test } from "@playwright/test";
import { mainMenu, openFromMenu, signIn } from "./helpers";

// Docs: Telemetry push, settings by agent. A new organization token comes
// with each agent's settings, the token filled in, and a token for
// everyone is listed as everyone's, not its maker's.
test("an organization token comes with each agent's settings", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Create a token" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Create a token" });
  await dialog.getByLabel("Access").selectOption("organization");
  await dialog.getByLabel("Token name").fill("Claude Team telemetry");
  await dialog.getByRole("button", { name: "Create a token" }).click();
  const settings = page.getByRole("group", { name: "Agent settings" });
  await expect(settings).toContainText('"CLAUDE_CODE_ENABLE_TELEMETRY": "1"');
  await expect(settings).toContainText('"OTEL_EXPORTER_OTLP_HEADERS": "Authorization=Bearer tc_org_');
  await expect(settings).toContainText("/api/v1/ingest/otlp");
  // On a cloud, Claude Code skips claude.ai's settings: the dialog says where they go instead.
  await expect(settings).toContainText("On Bedrock, Agent Platform or Foundry, Claude Code skips claude.ai's settings");
  // Codex, Copilot and Gemini get the docs' blocks with the same token.
  await settings.getByRole("button", { name: "Codex" }).click();
  await expect(settings).toContainText("/etc/codex/requirements.toml");
  await expect(settings).toContainText('headers = { "Authorization" = "Bearer tc_org_');
  await expect(settings).toContainText("/api/v1/ingest/otlp/v1/logs");
  await settings.getByRole("button", { name: "Copilot" }).click();
  await expect(settings).toContainText('OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer tc_org_');
  await settings.getByRole("button", { name: "Gemini" }).click();
  await expect(settings).toContainText("GEMINI_TELEMETRY_OTLP_PROTOCOL=http");
  await expect(settings).toContainText('GEMINI_TELEMETRY_OTLP_HEADERS="Authorization=Bearer tc_org_');
  const row = page.getByRole("table", { name: "API tokens" }).locator("tr").filter({ hasText: "Claude Team telemetry" });
  await expect(row.getByText("Everyone").filter({ visible: true })).toBeVisible();
});

// Docs: Telemetry push, a token for one person. The member sees the token
// made for her but only the org manager revokes it; her own tokens she
// revokes after a question.
test("a token made for a person is the org manager's to revoke", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Create a token" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Create a token" });
  await dialog.getByLabel("Access").selectOption("organization");
  await dialog.getByRole("combobox", { name: /^For/ }).selectOption({ label: "Only Mara Ortner" });
  await dialog.getByLabel("Token name").fill("Mara's laptop");
  await dialog.getByRole("button", { name: "Create a token" }).click();

  await mainMenu(page);
  await page.getByRole("button", { name: "Sign out" }).click();
  await signIn(page, "mara");
  await openFromMenu(page, "Settings");
  const tokens = page.getByRole("table", { name: "API tokens" });
  const hers = tokens.locator("tr").filter({ hasText: "Mara's laptop" });
  await expect(hers.getByText("Your org manager revokes it").filter({ visible: true })).toBeVisible();
  await expect(hers.getByRole("button", { name: "Revoke" })).toHaveCount(0);

  await page.getByRole("button", { name: "Create a token" }).first().click();
  const create = page.getByRole("dialog", { name: "Create a token" });
  await create.getByLabel("Token name").fill("ci");
  await create.getByRole("button", { name: "Create a token" }).click();
  const ci = tokens.locator("tr").filter({ has: page.getByText("ci", { exact: true }) });
  await ci.getByRole("button", { name: "Revoke" }).filter({ visible: true }).click();
  const ask = page.getByRole("dialog", { name: "Revoke ci?" });
  await expect(ask).toContainText("refused from now on");
  await ask.getByRole("button", { name: "Revoke" }).click();
  await expect(ci).toHaveCount(0);
  await expect(hers).toHaveCount(1);
});

// Docs: Telemetry push, the helper script. With a token for each of many
// people, the list finds one by name or person and shows the tokens that
// never sent anything, whose machines have not got them yet.
test("the token list finds a token and shows the ones never used", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Create a token" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Create a token" });
  await dialog.getByLabel("Access").selectOption("organization");
  await dialog.getByRole("combobox", { name: /^For/ }).selectOption({ label: "Only Mara Ortner" });
  await dialog.getByLabel("Token name").fill("Mara's laptop");
  await dialog.getByRole("button", { name: "Create a token" }).click();
  const tokens = page.getByRole("table", { name: "API tokens" });
  const bot = tokens.locator("tr").filter({ hasText: "review bot" });
  const mara = tokens.locator("tr").filter({ hasText: "Mara's laptop" });
  await expect(bot).toHaveCount(1);

  await page.getByLabel("Show tokens").selectOption("never");
  await expect(bot).toHaveCount(0);
  await expect(mara).toHaveCount(1);
  await page.getByLabel("Show tokens").selectOption("all");

  await page.getByLabel("Search tokens").fill("tom");
  await expect(bot).toHaveCount(1);
  await expect(mara).toHaveCount(0);
  await page.getByLabel("Search tokens").fill("nobody here");
  await expect(tokens).toContainText("No token matches.");
});

// Docs: Telemetry push, the helper script. A revoked token that a machine
// still sends shows with its last refused use.
test("a revoked token still sent shows its last refused use", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  const refused = page.getByRole("list", { name: "Revoked, still sent" });
  await expect(refused.getByText(/telemetry · Tom Lindqvist · /)).toBeVisible();
  await expect(refused.getByText(/last refused use/)).toBeVisible();
});
