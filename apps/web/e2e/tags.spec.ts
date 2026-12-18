import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: Tags. Tag values are records with default tags; a feature brings its
// project. Jira's sync map maps a Jira project onto a project.
test("an org manager adds a feature with its project and maps Jira", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Tags");
  const features = page.getByRole("table", { name: "Values of feature" });
  await expect(features.getByText("Checkout redesign").filter({ visible: true })).toBeVisible();
  // Contracts that bills brought are values of contract too.
  const contracts = page.getByRole("table", { name: "Values of contract" });
  await expect(contracts.getByText("Claude Team plan").filter({ visible: true })).toBeVisible();
  await page.getByRole("button", { name: "Add a feature value" }).click();
  const dialog = page.getByRole("dialog", { name: "Add a feature value" });
  await dialog.getByLabel("Key").fill("KD-3");
  await dialog.getByLabel("Title").fill("Gift cards");
  await dialog.getByLabel("Default tags").fill("project:shop");
  // Enter in the tags finishes the tags, not the dialog.
  await dialog.getByLabel("Default tags").press("Enter");
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(features.getByText("Gift cards").filter({ visible: true })).toBeVisible();

  // A client's dialog speaks of clients, not of features or the log.
  await page.getByRole("button", { name: "Add a client value" }).click();
  const client = page.getByRole("dialog", { name: "Add a client value" });
  await expect(client.getByText("Short, without spaces, such as acme")).toBeVisible();
  await expect(client.getByText("The name reports show, such as Acme GmbH")).toBeVisible();
  await expect(client.getByText(/KD-214|estimator|supersedes/)).toHaveCount(0);
  await client.getByRole("button", { name: "Cancel" }).click();

  await page.getByRole("button", { name: "Connect Jira" }).click();
  await page.getByLabel("Jira site").fill("https://kestrel.atlassian.net");
  await page.getByLabel("Atlassian account email").fill("n.varga@kestrel.example");
  await page.getByLabel("API token").fill("atl-token-1234");
  await page.getByRole("dialog", { name: "Connect Jira" }).getByRole("button", { name: "Connect Jira" }).click();
  await page.getByLabel("Project for KD").selectOption("shop");
  // On a phone the notices sit over the save button, and a pointer resting on
  // them keeps them open. Move it away and let them close first.
  await page.mouse.move(0, 0);
  await expect(page.getByRole("region", { name: "Notifications" }).getByRole("dialog")).toHaveCount(0, { timeout: 10_000 });
  await page.getByRole("button", { name: "Save the sync map" }).click();
  await expect(page.getByText("Sync map saved")).toBeVisible();
});
