import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: Rules. An organization rule runs back over unassigned sessions since
// the cutoff, so Tom's session in kestrel/tools lands on a project.
test("a people manager adds an organization rule", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Rules");
  await expect(page.getByRole("table", { name: "Organization rules" }).getByText("feature key in branch").filter({ visible: true })).toBeVisible();
  await page.getByRole("button", { name: "Add a rule" }).first().click();
  await page.getByLabel("Rule name").fill("repository kestrel/returns is Shop");
  await page.getByLabel("Signal").fill("repository");
  // Plain text, no regular expression: "is exactly" kestrel/returns.
  await page.getByRole("dialog").getByLabel("Match").selectOption("is");
  await page.getByRole("dialog").getByRole("textbox", { name: /^Text/ }).fill("kestrel/returns");
  await page.getByLabel("Sets tag name").selectOption("project");
  await page.getByLabel("Tag value").fill("shop");
  await page.getByRole("button", { name: "Add the rule" }).click();
  await expect(page.getByRole("table", { name: "Organization rules" }).getByText("repository kestrel/returns is Shop").filter({ visible: true })).toBeVisible();
  await expect(page.getByRole("table", { name: "Organization rules" }).getByText("repository ~ ^kestrel/returns$").filter({ visible: true })).toBeVisible();
});

// Docs: Rules. A rule may read any signal and set a contract; contract rules
// run back before the cutoff too.
test("a people manager remembers which contract an agent runs under", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Rules");
  await expect(page.getByRole("table", { name: "Organization rules" }).getByText("contract: claude-team").filter({ visible: true })).toBeVisible();
  await page.getByRole("button", { name: "Add a rule" }).first().click();
  await page.getByLabel("Rule name").fill("Codex is on the OpenAI API");
  await page.getByLabel("Signal").fill("agent_harness");
  await page.getByRole("dialog").getByLabel("Match").selectOption("pattern");
  await page.getByRole("dialog").getByLabel("Pattern").fill("^codex$");
  await page.getByLabel("Sets tag name").selectOption("contract");
  await page.getByLabel("Tag value").fill("openai-api");
  await page.getByRole("button", { name: "Add the rule" }).click();
  await expect(page.getByRole("table", { name: "Organization rules" }).getByText("Codex is on the OpenAI API").filter({ visible: true })).toBeVisible();
});

// Docs: Rules > Shipped rules, Bills > A Claude sign-in's contract. The rule we
// ship on Claude sign-ins is listed, and the contract it brought can be sent
// to the seat plan, which adds an organization rule.
test("an org manager sends a Claude sign-in's contract to the seat plan", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Rules");
  const shipped = page.getByRole("list", { name: "Shipped rules" });
  await expect(shipped.getByText("Claude sign-in")).toBeVisible();
  await expect(shipped.getByText("anthropic-6f1e2a3b")).toBeVisible();
  await openFromMenu(page, "Bills");
  const contracts = page.getByRole("table", { name: "Contracts" });
  await contracts.getByRole("button", { name: "Name or send it" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("combobox", { name: /^Its messages belong to/ }).selectOption("claude-team");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(contracts.getByText("anthropic-6f1e2a3b")).toHaveCount(0);
  await openFromMenu(page, "Rules");
  await expect(page.getByRole("table", { name: "Organization rules" }).getByText("Claude sign-in 6f1e2a3b is claude-team").filter({ visible: true })).toBeVisible();
});
