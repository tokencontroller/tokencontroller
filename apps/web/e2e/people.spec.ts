import { expect, test } from "@playwright/test";
import { openFromMenu, signIn } from "./helpers";

// Docs: People. An org manager imports people with their teams and other
// ids from a CSV file: the file is checked first, then imported.
test("an org manager imports people with their teams", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Import people" }).click();
  const dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles({
    name: "people.csv",
    mimeType: "text/csv",
    buffer: Buffer.from("email,name,team,other_ids\nmei@kestrel.example,Mei Lin,data,mei-gh\nt.lindqvist@kestrel.example,,web,tom-gh\n"),
  });
  await expect(dialog.getByText("1 to invite, 1 to change. New values: team: data.")).toBeVisible();
  await dialog.getByRole("button", { name: "Import" }).click();
  await expect(page.getByText("1 invited, 1 changed")).toBeVisible();
  const people = page.getByRole("table", { name: "People" });
  const mei = people.locator("tr").filter({ hasText: "Mei Lin" });
  await expect(mei.getByText("team: data").filter({ visible: true })).toBeVisible();
  await expect(mei.getByText("invited").filter({ visible: true })).toBeVisible();
  const tom = people.locator("tr").filter({ hasText: "Tom Lindqvist" });
  await expect(tom.getByText("tom-gh").filter({ visible: true })).toBeVisible();
});

// A row with an error stops the import until the file is fixed.
test("a file with an error imports nothing", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Import people" }).click();
  const dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles({ name: "people.csv", mimeType: "text/csv", buffer: Buffer.from("email,role\nmei@kestrel.example,people manager\n") });
  await expect(dialog.getByText("1 rows have an error")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Import" })).toBeDisabled();
});

// Docs: Telemetry push, who a message belongs to. An org manager adds the
// address a person's agent reports, such as a claude.ai login.
test("an org manager adds another id a person's agent reports", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Other ids of Tom Lindqvist" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: "Other ids" });
  await dialog.getByLabel("Emails and account ids").fill("Tom.Home@Example.com");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Other ids saved")).toBeVisible();
  const row = page.getByRole("table", { name: "People" }).locator("tr").filter({ hasText: "Tom Lindqvist" });
  await expect(row.getByText("tom.home@example.com").filter({ visible: true })).toBeVisible();
});

// An invite is one click from People; the dialog says the email explains
// the install.
test("an org manager invites a person from People", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Invite a person" }).click();
  const dialog = page.getByRole("dialog", { name: "Invite a person" });
  await expect(dialog.getByText("an email that says how to install and connect")).toBeVisible();
  await dialog.getByLabel("Work email").fill("lea@kestrel.example");
  await dialog.getByRole("button", { name: "Invite" }).click();
  await expect(dialog.getByText("Invited.")).toBeVisible();
});
