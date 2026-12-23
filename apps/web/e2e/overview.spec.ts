import { expect, test, type Page } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: How it works. The overview opens on this month; last month is the
// worked month: the cost of what the person may view, the checks of that
// month's bills and open deviations.
test("the org manager's overview is the worked month", async ({ page }) => {
  await signIn(page, "nadia");
  // This month (April) holds sessions that are not priced yet; no bill yet.
  await expect(page.getByText("1 Apr – 30 Apr 2026")).toBeVisible();
  await expect(page.getByText("No bill for these days yet.")).toBeVisible();
  // April's usage is on no client yet: To invoice is there all the same,
  // naming the step that puts usage on a client (onboarding round 7).
  await expect(page.getByRole("heading", { name: "To invoice" })).toBeVisible();
  await expect(page.getByText("No usage on a client yet.")).toBeVisible();
  await expect(page.getByText(/Until then everything stays internal, on no client: \$20\.00/)).toBeVisible();
  // Kestrel Digital has usage, bills and tags: no first steps.
  await expect(page.getByRole("heading", { name: "First steps" })).toHaveCount(0);
  await page.getByRole("button", { name: "Last month" }).click();
  // The headline is what the three bills charged, 270 + 300 + 250; the
  // 950 at the price table stands under it, 400 of it on the Claude Team plan.
  await expect(page.getByText("Billed", { exact: true })).toBeVisible();
  await expect(page.getByText("$820.00").first()).toBeVisible();
  await expect(page.getByText(/Usage at the price table \$950\.00, on a plan \$400\.00/)).toBeVisible();
  // Three checks, one per contract, by their titles.
  const checks = page.getByRole("list", { name: "Checks" });
  await expect(checks.getByText("Claude Team plan")).toBeVisible();
  await expect(checks.getByText("$270.00")).toBeVisible();
  await expect(checks.getByText("$250.00")).toBeVisible();
  // 950 = direct 700 + project work 100 + organization overhead 150.
  await expect(page.getByText("$100.00").first()).toBeVisible();
  await expect(page.getByText("−$567.50").first()).toBeVisible();
  // Docs: Reports, what to invoice. Acme's line for the invoice, by the
  // client's name: its 800 of cost less the 350 the plan's bill paid for
  // its usage on the plan (400 less 50 of extra usage), and the plan's 200.
  const invoice = page.getByRole("table", { name: "To invoice" });
  const acme = invoice.locator("tr").filter({ hasText: /Acme/ });
  await expect(acme.getByText("$650.00").filter({ visible: true })).toBeVisible();
  // The 20 no message explains: no card offers Put these on, so the hint says it stays internal (onboarding round 8).
  await expect(page.getByText(/No agent reported the usage behind it, so it stays internal/)).toBeVisible();
  await expect(page.getByText(/Put these on/)).toHaveCount(0);
  // All the lines add up to the three bills: 270 + 300 + 250. Every
  // message is billed, so the total says nothing of uncovered usage (onboarding round 9).
  await expect(page.getByText("All, as billed", { exact: true }).locator("..").getByText("$820.00")).toBeVisible();
  await expect(page.getByText(/plus usage no bill covers yet/)).toHaveCount(0);
});

test("an agent manager's overview is her own cost", async ({ page }) => {
  await signIn(page, "mara");
  await page.getByRole("button", { name: "Last month" }).click();
  await expect(page.getByText("$700.00").first()).toBeVisible();
  await expect(page.getByRole("heading", { name: "Your sessions to check" })).toBeVisible();
});

// Docs: People, spend on no person. An org manager sees on the Overview
// what waits on no person, and goes to People to say whose it is; an agent
// manager does not.
test("the org manager sees the spend on no person", async ({ page }) => {
  await signIn(page, "nadia");
  await expect(page.getByText("7 messages so far,")).toBeVisible();
  await expect(page.getByText("1 not priced yet")).toBeVisible();
  await expect(page.getByText(/1 named a member with a token of their own, which the token they came with cannot name; the other 6 named no member\./)).toBeVisible();
  await page.getByRole("link", { name: "Say whose they are" }).click();
  await expect(page).toHaveURL(/\/people#no-person$/);
  await expect(page.getByRole("heading", { name: "Spend on no person" })).toBeVisible();
});

test("an agent manager's overview has no spend on no person", async ({ page }) => {
  await signIn(page, "mara");
  await expect(page.getByRole("heading", { name: "Your sessions to check" })).toBeVisible();
  await expect(page.getByText("On no person:")).toHaveCount(0);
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
  await expect(steps.getByText("Telemetry and the API show up at once")).toBeVisible();
  await expect(steps.getByRole("link", { name: "Use the API" })).toBeVisible();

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

// Docs: Overview. A new organization with a seat plan's bill and no usage
// yet: the bill leads, not a big zero.
test("a month of bills and no usage leads with what was billed", async ({ page }) => {
  await newOrganization(page, "USD");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Add a bill" }).first().click();
  const add = page.getByRole("dialog", { name: "Add a bill" });
  await add.getByLabel("Name of the new contract").fill("Claude Team");
  await add.getByLabel("First day").fill("2026-04-01");
  await add.getByLabel("Last day").fill("2026-04-30");
  await add.getByLabel("Plan fee").fill("360");
  await add.getByRole("button", { name: "Add the bill" }).click();
  await openFromMenu(page, "Overview");
  await expect(page.getByText("Billed", { exact: true })).toBeVisible();
  await expect(page.getByText("$360.00").first()).toBeVisible();
  await expect(page.getByText(/Usage at the price table \$0\.00/)).toBeVisible();
});

// Docs: Bills, by hand. In a euro organization the bill form is in euros.
test("a euro organization's bill form starts in euros", async ({ page }) => {
  await newOrganization(page, "EUR");
  await openFromMenu(page, "Bills");
  await page.getByRole("button", { name: "Add a bill" }).first().click();
  await expect(page.getByRole("dialog", { name: "Add a bill" }).getByRole("combobox", { name: /^Currency/ })).toHaveValue("EUR");
});

async function newOrganization(page: Page, currency: string): Promise<void> {
  await page.goto("/sign-in");
  await page.getByLabel("Work email").fill("sabine@lindenblatt.example");
  await page.getByRole("button", { name: "Email me a link" }).click();
  await page.getByRole("button", { name: "Open the sign-in link" }).click();
  await page.getByRole("textbox", { name: "Organization" }).fill("Lindenblatt Digital");
  await page.getByLabel("Reporting currency").selectOption(currency);
  await page.getByRole("button", { name: "Create organization" }).click();
  await expect(page.getByRole("list", { name: "First steps" })).toBeVisible();
}

// Docs: Overview, quick start. Someone who saw the first steps unfinished
// sees them done, with the way to the first report, until they hide them.
test("first steps say they are done until hidden", async ({ page }) => {
  await signIn(page, "nadia");
  await page.evaluate(async () => {
    const organization = (await (await fetch("/api/v1/organization")).json()) as { id: string };
    localStorage.setItem(`tc-first-steps-seen-${organization.id}`, "1");
  });
  await page.reload();
  await expect(page.getByText("4 of 4 done")).toBeVisible();
  await expect(page.getByText(/Next is To invoice below/)).toBeVisible();
  await page.getByRole("button", { name: "Hide" }).click();
  await expect(page.getByRole("heading", { name: "First steps" })).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("heading", { name: "Your sessions to check" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "First steps" })).toHaveCount(0);
});

// Docs: Bills, a Claude sign-in's contract. Usage on a sign-in's own contract
// that nobody named counts on top of the bills: the Overview asks about it,
// above the figures and under Checks, until it is named or sent (onboarding round 8).
test("the overview asks to name a Claude sign-in's contract with usage", async ({ page }) => {
  await signIn(page, "nadia");
  await expect(page.getByText("Claude Code usage with no bill yet:")).toHaveCount(0);
  // An April session lands on the sign-in's contract, seen by someone who saw the first steps unfinished.
  await page.evaluate(async () => {
    await fetch("/api/v1/contract-assignments", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ contract: "anthropic-6f1e2a3b", sessions: ["apr-s6"] }) });
    const organization = (await (await fetch("/api/v1/organization")).json()) as { id: string };
    localStorage.setItem(`tc-first-steps-seen-${organization.id}`, "1");
  });
  await page.reload();
  // The next step is the orange note, not To invoice (onboarding round 9).
  await expect(page.getByText(/Next: say what your Claude sign-in is/)).toBeVisible();
  await expect(page.getByText(/Next is To invoice below/)).toHaveCount(0);
  const note = page.getByText("Claude Code usage with no bill yet:").locator("..");
  await expect(note).toBeVisible();
  await expect(note.getByText("anthropic-6f1e2a3b")).toBeVisible();
  const row = page.getByRole("list", { name: "Checks" }).locator("li").filter({ hasText: "anthropic-6f1e2a3b" });
  await expect(row.getByText("no bill")).toBeVisible();
  await expect(row.getByRole("button", { name: "Name or send it" })).toBeVisible();
  await note.getByRole("button", { name: "Name or send it" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("combobox", { name: /^Its messages belong to/ }).selectOption("claude-team");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Claude Code usage with no bill yet:")).toHaveCount(0);
  await expect(page.getByRole("list", { name: "Checks" }).getByText("anthropic-6f1e2a3b")).toHaveCount(0);
  await expect(page.getByText(/Next is To invoice below/)).toBeVisible();
  // The rule it added reads in words, not as a regular expression.
  await openFromMenu(page, "Rules");
  const rules = page.getByRole("table", { name: "Organization rules" });
  await expect(rules.getByText("Claude sign-in starts with 6f1e2a3b (any case)").filter({ visible: true })).toBeVisible();
  await expect(rules.getByText(/\(\?i\)/)).toHaveCount(0);
});

// Docs: Reports, what to invoice. Where a bill's card offers Put these on,
// the hint under No client names that card (onboarding round 8).
test("the to-invoice hint names the card that offers Put these on", async ({ page }) => {
  await signIn(page, "nadia");
  // Without Tom's hand assignment, S4 has no contract beside the API bill.
  await page.evaluate(async () => {
    await fetch("/api/v1/reversals", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ event_id: "con_seed_s4" }) });
  });
  await page.reload();
  await page.getByRole("button", { name: "Last month" }).click();
  await expect(page.getByText(/The Anthropic API card under Bills shows messages with no contract/)).toBeVisible();
});
