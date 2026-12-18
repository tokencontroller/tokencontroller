import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: Telemetry push, Claude Code. A new organization token comes with
// Claude Code's managed settings, the token filled in, and a token for
// everyone is listed as everyone's, not its maker's.
test("an organization token comes with Claude Code's settings", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Create a token" }).first().click();
  const dialog = page.getByRole("dialog", { name: "Create a token" });
  await dialog.getByLabel("Access").selectOption("organization");
  await dialog.getByLabel("Token name").fill("Claude Team telemetry");
  await dialog.getByRole("button", { name: "Create a token" }).click();
  const settings = page.getByRole("group", { name: "Claude Code settings" });
  await expect(settings).toContainText('"CLAUDE_CODE_ENABLE_TELEMETRY": "1"');
  await expect(settings).toContainText('"OTEL_EXPORTER_OTLP_HEADERS": "Authorization=Bearer tc_org_');
  await expect(settings).toContainText("/api/v1/ingest/otlp");
  const row = page.getByRole("table", { name: "API tokens" }).locator("tr").filter({ hasText: "Claude Team telemetry" });
  await expect(row.getByText("Everyone").filter({ visible: true })).toBeVisible();
});
