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
    buffer: Buffer.from("email,name,team,other_ids\nmei@kestrel.example,Mei Lin,data,mei-gh\nt.lindqvist@kestrel.example,,web,tom-lindqvist\n"),
  });
  // Tom's GitHub login waited on no person with 2 messages: they move to him.
  await expect(dialog.getByText("1 to invite, 1 to change. New values: team: data. 2 messages on no person will move to the people in the file.")).toBeVisible();
  await dialog.getByRole("button", { name: "Import" }).click();
  await expect(page.getByText("1 invited, 1 changed")).toBeVisible();
  const people = page.getByRole("table", { name: "People" });
  const mei = people.locator("tr").filter({ hasText: "Mei Lin" });
  await expect(mei.getByText("team: data").filter({ visible: true })).toBeVisible();
  await expect(mei.getByText("invited").filter({ visible: true })).toBeVisible();
  const tom = people.locator("tr").filter({ hasText: "Tom Lindqvist" });
  await expect(tom.getByText("tom-lindqvist").filter({ visible: true })).toBeVisible();
});

// A row with an error stops the import until the file is fixed.
test("a file with an error imports nothing", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Import people" }).click();
  const dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles({ name: "people.csv", mimeType: "text/csv", buffer: Buffer.from("email,role\nmei@kestrel.example,people manager\n") });
  await expect(dialog.getByText("1 row has an error")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Import" })).toBeDisabled();
});

// Docs: People, import from a file. People imported without invites get
// theirs later in one action, and a second import says who still has none.
test("an org manager invites everyone an import did not", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  const file = { name: "people.csv", mimeType: "text/csv", buffer: Buffer.from("email,name\nmei@kestrel.example,Mei Lin\nkira@kestrel.example,Kira Ivanova\n") };
  await page.getByRole("button", { name: "Import people" }).click();
  let dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles(file);
  await expect(dialog.getByText("2 to invite, 0 to change.")).toBeVisible();
  await dialog.getByRole("checkbox", { name: "Email each new person an invite" }).click();
  // Unticked, nobody is invited: the preview says so (onboarding round 8).
  await expect(dialog.getByText("2 to add without an invite, 0 to change.")).toBeVisible();
  await dialog.getByRole("button", { name: "Import" }).click();
  await expect(page.getByText("2 added without an invite, 0 changed")).toBeVisible();
  const people = page.getByRole("table", { name: "People" });
  await expect(people.locator("tr").filter({ hasText: "Mei Lin" }).getByText("not invited yet").filter({ visible: true })).toBeVisible();

  // The same file again: nobody new, and it says two were never sent theirs.
  await page.getByRole("button", { name: "Import people" }).click();
  dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles(file);
  await expect(dialog.getByText("0 to invite, 0 to change. 2 in the file were never sent an invite.")).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();

  await expect(page.getByText("2 people were never sent their invite")).toBeVisible();
  await page.getByRole("button", { name: "Invite all not yet invited" }).click();
  dialog = page.getByRole("dialog", { name: "Invite all not yet invited" });
  await dialog.getByLabel("How they send usage").selectOption("telemetry");
  await dialog.getByRole("button", { name: "Send 2 invites" }).click();
  await expect(page.getByText("2 invites sent")).toBeVisible();
  await expect(page.getByRole("button", { name: "Invite all not yet invited" })).toHaveCount(0);
  await expect(people.getByText("not invited yet")).toHaveCount(0);
});

// Docs: Self-hosting, without a mail server; People, inviting. No email
// goes out: People shows each link to pass on, and a person whose link was
// shown counts as invited. Nothing offers to email everyone.
test("without a mail server, a shown invite link counts as invited", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.evaluate(async () => {
    await fetch("/api/v1/members/import", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ csv: "email,name\nmei@kestrel.example,Mei Lin\n", send_invites: false }) });
    const key = "tc-mock-db-2";
    const db = JSON.parse(sessionStorage.getItem(key) ?? "{}") as Record<string, unknown>;
    sessionStorage.setItem(key, JSON.stringify({ ...db, noMailServer: true }));
  });
  await page.reload();
  await expect(page.getByText(/1 person has not had their invite link yet\. This service has no mail server/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Invite all not yet invited" })).toHaveCount(0);
  const people = page.getByRole("table", { name: "People" });
  const mei = people.locator("tr").filter({ hasText: "Mei Lin" });
  await expect(mei.getByText("not invited yet").filter({ visible: true })).toBeVisible();
  await mei.getByRole("button", { name: "Show the invite link of Mei Lin" }).filter({ visible: true }).click();
  const dialog = page.getByRole("dialog", { name: "Invite link" });
  await expect(dialog.getByText(/\/i\//)).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(mei.getByText("not invited yet")).toHaveCount(0);
  await expect(mei.getByText("invited", { exact: true }).filter({ visible: true })).toBeVisible();
  await expect(page.getByText(/not had their invite link yet/)).toHaveCount(0);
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
  await expect(dialog.getByText("They join as an agent manager")).toBeVisible();
  // No organization token yet: the invite defaults to installing tc, and
  // the org manager may pick telemetry instead.
  await expect(dialog.getByText(/Telemetry is not set up yet/)).toBeVisible();
  const setup = dialog.getByLabel("How they send usage");
  await expect(setup).toHaveValue("install");
  await setup.selectOption("telemetry");
  await expect(dialog.getByText("The email says there is nothing to install").first()).toBeVisible();
  await dialog.getByLabel("Work email").fill("lea@kestrel.example");
  await dialog.getByRole("button", { name: "Invite" }).click();
  await expect(dialog.getByText("Invited.")).toBeVisible();
});

// Docs: People, spend on no person. An id that came with no-person spend
// is given to its member in one click, and the spend moves to them.
test("an org manager says whose a no-person id is", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  const ids = page.getByRole("table", { name: "Ids on no person" });
  // A message counts once, under its first id; the others it sent stand beside it.
  await expect(ids.locator("tr").filter({ hasText: "mara@home.example" }).getByText("also sent user.id=mara-k").filter({ visible: true })).toBeVisible();
  const row = ids.locator("tr").filter({ hasText: "tom-lindqvist" });
  // A typeahead, not a list of every member: type part of a name.
  await row.getByLabel("Whose is tom-lindqvist").filter({ visible: true }).fill("lindqvist");
  await row.getByRole("button", { name: "This is Tom Lindqvist" }).filter({ visible: true }).click();
  await expect(page.getByText("2 messages moved to Tom Lindqvist")).toBeVisible();
  await expect(ids.getByText("tom-lindqvist")).toHaveCount(0);
  const claims = page.getByRole("table", { name: "Ids that named someone" });
  // One machine sent it: shown plainly, with no warning (onboarding round 8).
  const tomRow = claims.locator("tr").filter({ hasText: "tom-lindqvist" });
  await expect(tomRow.getByText("tom-mbp").filter({ visible: true })).toBeVisible();
  await expect(tomRow.getByText("several machines")).toHaveCount(0);
  // Tom's address came from two machines: marked.
  await expect(claims.locator("tr").filter({ hasText: "t.lindqvist@kestrel.example" }).getByText("several machines").filter({ visible: true })).toBeVisible();
  // A token made for Tom whose agent sent Mara's address: the messages stay on Tom, and the id stands out.
  const mismatches = page.getByRole("table", { name: "Tokens for one person that named someone else" });
  await expect(mismatches.locator("tr").filter({ hasText: "Tom Lindqvist" }).getByText("m.ortner@kestrel.example").filter({ visible: true })).toBeVisible();

});

// Docs: Telemetry push, the helper script. The shared token cannot name a
// member with a token of their own: the claim stays on no person, flagged,
// until an org manager says whose it is (onboarding round 9).
test("a claim through the shared token on someone with their own token stays until an org manager moves it", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  const ids = page.getByRole("table", { name: "Ids on no person" });
  const row = ids.locator("tr").filter({ hasText: "p.raman@kestrel.example" });
  await expect(row.getByText("claimed through the shared token").filter({ visible: true })).toBeVisible();
  await expect(row.getByText("Priya Raman has a token of their own, so only you can say these are theirs.").filter({ visible: true })).toBeVisible();
  await row.getByRole("button", { name: "This is Priya Raman" }).filter({ visible: true }).click();
  await expect(page.getByText("1 message moved to Priya Raman")).toBeVisible();
  await expect(ids.getByText("p.raman@kestrel.example")).toHaveCount(0);
});

// Docs: People, import from a file. The import button counts the invites it sends.
test("an import says how many invites it sends", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Import people" }).click();
  const dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles({ name: "people.csv", mimeType: "text/csv", buffer: Buffer.from("email,team\nzoe@kestrel.example,web\nomar@kestrel.example,web\n") });
  await expect(dialog.getByRole("button", { name: "Import and send 2 invites" })).toBeVisible();
  await dialog.getByRole("checkbox", { name: "Email each new person an invite" }).click();
  await expect(dialog.getByRole("button", { name: "Import", exact: true })).toBeVisible();
});

// Docs: Telemetry push, a gateway token. A Claude apps gateway's sign-in
// names Priya, who has a token of her own; People marks it as its sign-in.
test("an id a gateway relayed with a gateway token shows as its sign-in", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  const row = page.getByRole("table", { name: "Ids that named someone" }).locator("tr").filter({ hasText: "Priya Raman" });
  await expect(row.getByText("gateway sign-in").filter({ visible: true })).toBeVisible();
  await expect(row.getByText("several machines")).toHaveCount(0);
});

// Docs: Telemetry push, a gateway token. Made for a Claude apps gateway, it
// comes with the gateway.yaml lines instead of settings for machines.
test("an org manager makes a gateway token", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Create a token" }).click();
  const dialog = page.getByRole("dialog", { name: "Create a token" });
  await dialog.getByLabel("Access").selectOption("organization");
  await dialog.getByRole("combobox", { name: /^For/ }).selectOption("gateway");
  await expect(dialog.getByText(/Never put it on a machine/)).toBeVisible();
  await dialog.getByLabel("Token name").fill("Claude apps gateway");
  await dialog.getByRole("button", { name: "Create a token" }).click();
  await expect(page.getByRole("group", { name: "Claude apps gateway settings" }).getByText(/forward_to/)).toBeVisible();
  await expect(page.getByRole("group", { name: "Claude apps gateway settings" }).getByText(/Bearer \$\{TC_GATEWAY_TOKEN\}/)).toBeVisible();
  await expect(page.getByRole("group", { name: "Agent settings" })).toHaveCount(0);
  const row = page.getByRole("table", { name: "API tokens" }).locator("tr").filter({ hasText: "Claude apps gateway" });
  await expect(row.getByText("gateway", { exact: true }).filter({ visible: true })).toBeVisible();
});

// Docs: People, spend on no person. Messages that came with no id at all
// show by agent and machine, so the spend is never hidden.
test("spend with no id shows by agent and machine", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  // A line at the top of People says what waits on no person, with a jump to it.
  await expect(page.getByText("7 messages,")).toBeVisible();
  await expect(page.getByRole("link", { name: "Say whose they are" })).toHaveAttribute("href", "#no-person");
  const noId = page.getByRole("table", { name: "Messages with no id" });
  const row = noId.locator("tr").filter({ hasText: "codex-cli" });
  await expect(row.getByText("build-01").filter({ visible: true })).toBeVisible();
  await expect(row.getByText("$0.90").filter({ visible: true })).toBeVisible();
  // A Copilot model GitHub does not price: not priced yet, as on Bills and Reports, never $0.00.
  const copilot = noId.locator("tr").filter({ hasText: "copilot-cli" });
  await expect(copilot.getByText("not priced yet").filter({ visible: true })).toBeVisible();
  await expect(copilot.getByText("$0.00")).toHaveCount(0);
  await expect(page.getByText("Every message names a member.")).toHaveCount(0);
});

// Docs: Telemetry push, a token for one person. Everything sent with it is
// theirs, whatever the agent claims.
test("an org manager makes an organization token for one person", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Create a token" }).click();
  const dialog = page.getByRole("dialog", { name: "Create a token" });
  await dialog.getByLabel("Access").selectOption("organization");
  await expect(dialog.getByText("Starts with tc_org_.")).toBeVisible();
  await dialog.getByRole("combobox", { name: /^For/ }).selectOption({ label: "Only Mara Ortner" });
  await dialog.getByLabel("Token name").fill("Mara's laptop");
  await dialog.getByRole("button", { name: "Create a token" }).click();
  const row = page.getByRole("table", { name: "API tokens" }).locator("tr").filter({ hasText: "Mara's laptop" });
  await expect(row.getByText("one person").filter({ visible: true })).toBeVisible();
});

// Docs: Telemetry push, a token for one person. Tokens for many people at
// once come as a file of email and token for device management.
test("an org manager makes a token for each person at once", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "Settings");
  await page.getByRole("button", { name: "Tokens for each person" }).click();
  const dialog = page.getByRole("dialog", { name: "Tokens for each person" });
  await dialog.getByRole("combobox", { name: /^For/ }).selectOption("these");
  await dialog.getByLabel("Emails").fill("email,team\nm.ortner@kestrel.example,web\nnobody@kestrel.example,web\n");
  await expect(dialog.getByText("2 found.")).toBeVisible();
  await dialog.getByRole("button", { name: "Create and download" }).click();
  await expect(dialog.getByText(/Not a member: nobody@kestrel.example/)).toBeVisible();
  await dialog.getByLabel("Emails").fill("m.ortner@kestrel.example");
  const download = page.waitForEvent("download");
  await dialog.getByRole("button", { name: "Create and download" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toBe("tokens-for-each-person.csv");
  await expect(dialog.getByText(/1 token is in tokens-for-each-person.csv/)).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  const row = page.getByRole("table", { name: "API tokens" }).locator("tr").filter({ hasText: "telemetry" });
  await expect(row.getByText("one person").filter({ visible: true })).toBeVisible();
});

// Docs: People. With many members, a search narrows the list by name,
// email, attribute or other id.
test("a search narrows the people list", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  const list = page.getByRole("table", { name: "People" });
  await page.getByLabel("Search people").fill("ortner");
  await expect(list.getByText("m.ortner@kestrel.example").filter({ visible: true })).toBeVisible();
  await expect(list.getByText("n.varga@kestrel.example")).toHaveCount(0);
  await page.getByLabel("Search people").fill("nobody-here");
  await expect(list.getByText("No one matches.")).toBeVisible();
});

// Docs: People, import from a file. A re-import never promises to move a
// claim through the shared token onto someone with a token of their own:
// the preview counts by the rule the move uses (onboarding round 8).
test("an import preview says a refused claim stays on no person", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Import people" }).click();
  const dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles({ name: "people.csv", mimeType: "text/csv", buffer: Buffer.from("email,name\np.raman@kestrel.example,Priya Raman\n") });
  await expect(dialog.getByText("1 message claimed through the shared token stays on no person: whoever it names has a token of their own.", { exact: false })).toBeVisible();
  await expect(dialog.getByText(/will move to the people in the file/)).toHaveCount(0);
  const row = dialog.getByRole("table", { name: "Rows in the file" }).locator("tr").filter({ hasText: "p.raman@kestrel.example" });
  await expect(row.getByText("1 message naming them stays on no person")).toBeVisible();
});

// Docs: People, import from a file. Google Workspace's user download reads
// as it comes: its own column names, columns that are no attribute name and
// suspended accounts left out.
test("an org manager imports a Google Workspace user download", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.getByRole("button", { name: "Import people" }).click();
  const dialog = page.getByRole("dialog", { name: "Import people" });
  await dialog.getByLabel("CSV file").setInputFiles({
    name: "User_Download.csv",
    mimeType: "text/csv",
    buffer: Buffer.from("First Name [Required],Last Name [Required],Email Address [Required],Password [Required],Org Unit Path [Required],Department,Status [READ ONLY]\nMei,Lin,mei@kestrel.example,****,/Engineering,product,Active\nOld,Hand,old@kestrel.example,****,/,product,Suspended\n"),
  });
  await expect(dialog.getByText("1 to invite, 0 to change.", { exact: false })).toBeVisible();
  await expect(dialog.getByText(/1 suspended or disabled in the directory is left out/)).toBeVisible();
  await expect(dialog.getByText("Left out, no attribute names: password, org unit path.", { exact: false })).toBeVisible();
  await dialog.getByRole("button", { name: "Import" }).click();
  await expect(page.getByText("1 invited, 0 changed")).toBeVisible();
  await expect(page.getByRole("table", { name: "People" }).locator("tr").filter({ hasText: "Mei Lin" }).getByText("department: product").filter({ visible: true })).toBeVisible();
});

// Docs: People. Hundreds of members show 25 at a time, so the sections
// under the list stay near.
test("a long people list shows a page at a time", async ({ page }) => {
  await signIn(page, "nadia");
  await openFromMenu(page, "People");
  await page.evaluate(async () => {
    for (let n = 0; n < 30; n += 1) await fetch("/api/v1/members", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ email: `eng${String(n).padStart(3, "0")}@kestrel.example` }) });
  });
  await page.reload();
  const pages = page.getByRole("navigation", { name: "Pages of People" });
  await expect(pages.getByText(/^1–25 of \d+$/)).toBeVisible();
  await pages.getByRole("button", { name: "Next" }).click();
  await expect(pages.getByText(/^26–\d+ of \d+$/)).toBeVisible();
  // A search looks through everyone, not only the page shown.
  await page.getByLabel("Search people").fill("eng029");
  await expect(page.getByRole("table", { name: "People" }).getByText("eng029@kestrel.example").filter({ visible: true })).toBeVisible();
});
