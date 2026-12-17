import { expect, test } from "@playwright/test";
import { signIn } from "./helpers";

// Docs: How it works. The overview opens on this month; last month is the
// worked month: the cost of what the person may view, the checks of that
// month's bills and open deviations.
test("the org manager's overview is the worked month", async ({ page }) => {
  await signIn(page, "nadia");
  // This month (April) holds sessions that are not priced yet; no bill yet.
  await expect(page.getByText("1 Apr – 30 Apr 2026")).toBeVisible();
  await expect(page.getByText("No bill for these days yet.")).toBeVisible();
  // Kestrel Digital has usage, bills and tags: no first steps.
  await expect(page.getByRole("heading", { name: "First steps" })).toHaveCount(0);
  await page.getByRole("button", { name: "Last month" }).click();
  await expect(page.getByText("$950.00").first()).toBeVisible();
  // Three checks, one per contract; 400 of the 950 ran on the Claude Team plan.
  const checks = page.getByRole("list", { name: "Checks" });
  await expect(checks.getByText("$270.00")).toBeVisible();
  await expect(checks.getByText("$250.00")).toBeVisible();
  await expect(page.getByText("On a plan $400.00")).toBeVisible();
  // 950 = direct 700 + project overhead 100 + organization overhead 150.
  await expect(page.getByText("$100.00").first()).toBeVisible();
  await expect(page.getByText("−$567.50").first()).toBeVisible();
});

test("an agent manager's overview is her own cost", async ({ page }) => {
  await signIn(page, "mara");
  await page.getByRole("button", { name: "Last month" }).click();
  await expect(page.getByText("$700.00").first()).toBeVisible();
  await expect(page.getByRole("heading", { name: "Your sessions to check" })).toBeVisible();
});

// Docs: Overview, quick start. A new organization sees its first steps; each
// is done from its own data, and the panel goes once all four are done.
test("a new organization sees its first steps until they are done", async ({ page }) => {
  await page.goto("/sign-in");
  await page.getByLabel("Work email").fill("founder@new-org.example");
  await page.getByRole("button", { name: "Email me a link" }).click();
  await page.getByRole("button", { name: "Open the sign-in link" }).click();
  await page.getByRole("textbox", { name: "Organization" }).fill("Kestrel Digital");
  await page.getByRole("button", { name: "Create organization" }).click();
  const steps = page.getByRole("list", { name: "First steps" });
  await expect(steps).toBeVisible();
  await expect(page.getByText("0 of 4 done")).toBeVisible();
  await expect(steps.getByText("Telemetry shows up as the agent works")).toBeVisible();

  // A tag value: the third step is done.
  const tagged = await page.evaluate(async () => (await fetch("/api/v1/tags/client/values", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ key: "acme" }) })).status);
  expect(tagged).toBe(201);
  await page.reload();
  await expect(page.getByText("1 of 4 done")).toBeVisible();
  await expect(steps.locator("li").filter({ hasText: "Tag the work" }).getByText("done", { exact: true })).toBeVisible();

  // Inviting is a first step too, and leads to People.
  await steps.locator("li").filter({ hasText: "Invite your team" }).getByRole("link", { name: "People" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "People" })).toBeVisible();
});
