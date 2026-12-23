import { useMutation, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import type { InviteSetup, Member, NoIdSpend, PeopleImported, TelemetryPeople, UnmatchedId } from "@/api/contract";
import { api } from "@/api/endpoints";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CheckField } from "@/components/ui/checkbox";
import { Dialog } from "@/components/ui/dialog";
import { Loading, Note, PageHeader, Section } from "@/components/ui/display";
import { Field, FormError, Input, Select } from "@/components/ui/form";
import { SpendCost } from "@/components/controls";
import { DataTable } from "@/components/ui/table";
import { notify } from "@/components/ui/toast";
import { additions } from "@/lib/additions";
import { describeFilter, displayName, formatDate, counted } from "@/lib/format";
import { refreshAll, useAttributes, useMe, usePeople, usePersonName } from "@/lib/queries";
import { hasRole, roleHint, roleLabel } from "@/lib/roles";
import { FileDrop } from "@/routes/bills-upload";

// Docs: People. Everyone in the organization, their attributes and the ids
// their agents report; an org manager invites one person or imports many
// from a CSV file.
export function PeoplePage(): ReactNode {
  const me = useMe();
  const people = usePeople();
  const orgManager = hasRole(me.person, "org_manager");
  const [inviting, setInviting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [naming, setNaming] = useState<Member | null>(null);
  const [sendingAll, setSendingAll] = useState(false);
  // Without a mail server, Send invite shows the person's link to pass on.
  const [shownLink, setShownLink] = useState<{ email: string; url: string } | null>(null);
  const noMail = !me.mail_server;
  // With hundreds of members, a filter on name, email, attribute or other id.
  const [search, setSearch] = useState("");
  const words = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const shown = (people.data ?? []).filter((p) => {
    const text = [displayName(p), p.email, ...Object.entries(p.attributes).map(([k, v]) => `${k}=${v} ${v}`), ...p.other_ids].join(" ").toLowerCase();
    return words.every((w) => text.includes(w));
  });
  // People invited and never sent the invite, such as after an import without invites.
  const unsent = (people.data ?? []).filter(notSent);
  const resend = useMutation({
    mutationFn: (p: Member) => api.resendInvite(p.id),
    onSuccess: async (answer, p) => {
      await refreshAll();
      if (answer.no_mail_server) setShownLink({ email: answer.member.email, url: answer.invite_url });
      else notify(`Invite sent ${notSent(p) ? "" : "again "}to ${answer.member.email}`);
    },
  });
  return (
    <>
      <PageHeader
        title="People"
        lead="Everyone in the organization, their attributes, and the ids their agents report."
        actions={
          orgManager ? (
            <>
              <Button onClick={() => setImporting(true)}>Import people</Button>
              <Button variant="primary" onClick={() => setInviting(true)}>Invite a person</Button>
            </>
          ) : null
        }
      />
      {additions.parts.PeopleNote ? <additions.parts.PeopleNote /> : null}
      {orgManager ? <NoPersonSummary /> : null}
      {orgManager && unsent.length ? (
        <Note>
          <span className="inline-flex flex-wrap items-center gap-x-3 gap-y-2">
            {noMail
              ? `${counted(unsent.length, "person", "people")} ${unsent.length === 1 ? "has" : "have"} not had their invite link yet. This service has no mail server, so no email goes out: choose Show link beside each and pass it on.`
              : `${counted(unsent.length, "person", "people")} ${unsent.length === 1 ? "was" : "were"} never sent their invite, such as after an import without invites.`}
            {noMail ? null : <Button size="sm" variant="primary" onClick={() => setSendingAll(true)}>Invite all not yet invited</Button>}
          </span>
        </Note>
      ) : null}
      <Section
        title="Members"
        flush
        hint="Roles and grants are under Grants and roles. Attributes such as team come from here or from Attributes, never from what an agent sends."
        actions={<Input type="search" aria-label="Search people" placeholder="Search name, email, team" className="w-56" value={search} onChange={(e) => setSearch(e.target.value)} />}
      >
        {!people.data ? (
          <div className="px-5 pb-5"><Loading /></div>
        ) : (
          <DataTable
            key={search}
            caption="People"
            stack
            pageSize={PAGE}
            rows={shown}
            rowKey={(p) => p.id}
            empty={words.length ? "No one matches." : "No people yet."}
            columns={[
              { key: "name", header: "Person", cell: (p) => <span className="inline-flex flex-col items-end sm:items-start"><span className="flex items-center gap-1.5 font-medium">{displayName(p)}{notSent(p) ? <Badge tone="exception">not invited yet</Badge> : p.status === "invited" ? <Badge>invited</Badge> : null}</span><span className="text-caption text-muted">{p.email}</span></span> },
              { key: "role", header: "Role", wide: true, cell: (p) => <span className="inline-flex flex-col">{roleLabel[p.role]}<span className="text-caption text-muted">{roleHint[p.role]}</span></span> },
              { key: "attributes", header: "Attributes", cell: (p) => <span className="text-ink-soft">{Object.keys(p.attributes).length ? describeFilter(p.attributes) : "none"}</span> },
              {
                key: "other_ids",
                header: "Other ids",
                cell: (p) => (
                  <span className="inline-flex items-center gap-2">
                    <span className="text-ink-soft">{p.other_ids.join(", ") || "none"}</span>
                    {orgManager ? <Button size="sm" variant="ghost" aria-label={`Other ids of ${displayName(p)}`} onClick={() => setNaming(p)}>Edit</Button> : null}
                  </span>
                ),
              },
              { key: "act", header: "", align: "right", cell: (p) => (orgManager && p.status === "invited" ? <Button size="sm" variant="ghost" aria-label={noMail ? `Show the invite link of ${displayName(p)}` : notSent(p) ? `Send the invite to ${displayName(p)}` : `Send the invite to ${displayName(p)} again`} onClick={() => resend.mutate(p)}>{noMail ? "Show link" : notSent(p) ? "Send invite" : "Send again"}</Button> : null) },
            ]}
          />
        )}
        {resend.error ? <div className="px-5 py-3"><FormError error={resend.error} /></div> : null}
      </Section>
      {orgManager ? <TelemetryIds /> : null}
      {inviting ? <InviteDialog onClose={() => setInviting(false)} /> : null}
      {importing ? <ImportDialog onClose={() => setImporting(false)} /> : null}
      {naming ? <OtherIdsDialog person={naming} onClose={() => setNaming(null)} /> : null}
      {sendingAll ? <SendUnsentDialog count={unsent.length} onClose={() => setSendingAll(false)} /> : null}
      {shownLink ? <InviteLinkDialog email={shownLink.email} url={shownLink.url} onClose={() => setShownLink(null)} /> : null}
    </>
  );
}

/** Rows a long list on People shows at a time (onboarding round 8: 200 people made the page 17,000 px tall). */
const PAGE = 25;

/** Invited, not signed in, and never sent the invite. */
function notSent(p: Member): boolean {
  // Without a mail server, a link shown to an org manager was passed on by them: invited.
  return p.status === "invited" && !p.invite_sent_at && !p.invite_link_shown_at;
}

// Docs: People, inviting. How people send usage decides what the invite
// says: nothing to install when the organization pushes telemetry from
// managed settings, else install tc and the Claude Code mod.
function useSetup(): [InviteSetup, (setup: InviteSetup) => void, boolean] {
  const me = useMe();
  const sendsTelemetry = me.organization.sends_telemetry;
  const [setup, setSetup] = useState<InviteSetup>(sendsTelemetry ? "telemetry" : "install");
  return [setup, setSetup, sendsTelemetry];
}

function SetupField({ setup, onChange, sendsTelemetry }: { setup: InviteSetup; onChange: (setup: InviteSetup) => void; sendsTelemetry: boolean }) {
  return (
    <>
      {!sendsTelemetry ? (
        <Note>
          Telemetry is not set up yet, so invites ask people to install tc and the Claude Code mod. If you roll out telemetry from managed settings, pick it here and the email says there is nothing to install.
        </Note>
      ) : null}
      <Field label="How they send usage" hint={setup === "telemetry" ? "The email says there is nothing to install: their agents send usage through the settings you roll out." : "The email gives the steps to install tc and the Claude Code mod, and to connect tc with the invite."}>
        <Select value={setup} onChange={(e) => onChange(e.target.value === "telemetry" ? "telemetry" : "install")}>
          <option value="telemetry">Telemetry from managed settings: nothing to install</option>
          <option value="install">They install tc and the Claude Code mod</option>
        </Select>
      </Field>
    </>
  );
}

/** A person's invite link on a service with no mail server, to pass on by hand. */
function InviteLinkDialog({ email, url, onClose }: { email: string; url: string; onClose: () => void }) {
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose(); }} title="Invite link" description={`No email sent: this service has no mail server. This link opens the invite page of ${email}; it does not sign them in. Signing in needs a mail server (TC_SMTP_URL), or a link that whoever runs the service prints with tokencontroller sign-in-link.`}>
      <div className="flex flex-col gap-3">
        <code className="break-all rounded bg-hover p-3 font-mono text-caption">{url}</code>
        <div className="flex justify-end gap-2">
          <Button onClick={() => void navigator.clipboard.writeText(url).then(() => notify("Copied"))}>Copy</Button>
          <Button variant="primary" onClick={onClose}>Done</Button>
        </div>
      </div>
    </Dialog>
  );
}

/** Sends every invite nobody was sent, with one toast that counts them. */
function SendUnsentDialog({ count, onClose }: { count: number; onClose: () => void }) {
  const [setup, setSetup, sendsTelemetry] = useSetup();
  const send = useMutation({
    mutationFn: () => api.sendUnsentInvites(setup),
    onSuccess: async (answer) => {
      await refreshAll();
      if (answer.no_mail_server) notify("No email sent: this service has no mail server. Send each person their link with Send invite.");
      else notify(answer.not_sent ? `${counted(answer.sent, "invite")} sent, ${String(answer.not_sent)} not sent: try again later` : `${counted(answer.sent, "invite")} sent`);
      onClose();
    },
  });
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose(); }} title="Invite all not yet invited" description={`${counted(count, "person", "people")} ${count === 1 ? "is" : "are"} on People and never got their invite. Each gets one email with their link.`}>
      <div className="flex flex-col gap-4">
        <SetupField setup={setup} onChange={setSetup} sendsTelemetry={sendsTelemetry} />
        <FormError error={send.error} />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={send.isPending} onClick={() => send.mutate()}>{`Send ${counted(count, "invite")}`}</Button>
        </div>
      </div>
    </Dialog>
  );
}

// Docs: Telemetry push, who a message belongs to. Telemetry that names any
// of these ids is the person's.
function OtherIdsDialog({ person, onClose }: { person: Member; onClose: () => void }) {
  const [ids, setIds] = useState(person.other_ids.join(", "));
  const save = useMutation({
    mutationFn: () => api.updateMember(person.id, { other_ids: ids.split(/[\s,;]+/).filter((id) => id.length > 0) }),
    onSuccess: async () => {
      await refreshAll();
      notify("Other ids saved");
      onClose();
    },
  });
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose(); }} title="Other ids" description={`Telemetry that names one of these is ${displayName(person)}'s, besides ${person.email}.`}>
      <form className="flex flex-col gap-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
        <Field label="Emails and account ids" hint="Such as a claude.ai login or a GitHub login. Separate several with a comma."><Input value={ids} onChange={(e) => setIds(e.target.value)} /></Field>
        <FormError error={save.error} />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={save.isPending}>Save</Button>
        </div>
      </form>
    </Dialog>
  );
}

/** Invites one person; their mail says how to install and connect. */
export function InviteDialog({ onClose }: { onClose: () => void }): ReactNode {
  const [email, setEmail] = useState("");
  const [name, setName] = useState("");
  const [link, setLink] = useState<string | null>(null);
  const [noMail, setNoMail] = useState(false);
  const [setup, setSetup, sendsTelemetry] = useSetup();
  const invite = useMutation({
    mutationFn: () => api.addMember({ email: email.trim(), setup, ...(name.trim() ? { name: name.trim() } : {}) }),
    onSuccess: async (answer) => {
      await refreshAll();
      setLink(answer.invite_url);
      setNoMail(answer.no_mail_server);
    },
  });
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose(); }} title="Invite a person" description="They join as an agent manager: they see only their own agents' usage and what it costs. Change the role later under Grants and roles.">
      {link ? (
        <div className="flex flex-col gap-3 text-body">
          <p>{noMail ? "Invited. No email sent: this service has no mail server. This link opens their invite page; it does not sign them in. Signing in needs a mail server (TC_SMTP_URL), or a link that whoever runs the service prints with tokencontroller sign-in-link:" : "Invited. They got an email; this is the same link:"}</p>
          <code className="break-all rounded-md bg-hover px-2 py-1 font-mono text-small ring-1 ring-inset ring-line">{link}</code>
          <div className="flex justify-end"><Button variant="primary" onClick={onClose}>Done</Button></div>
        </div>
      ) : (
        <form className="flex flex-col gap-4" onSubmit={(e) => { e.preventDefault(); invite.mutate(); }}>
          <Field label="Work email"><Input type="email" value={email} onChange={(e) => setEmail(e.target.value)} /></Field>
          <Field label="Name"><Input value={name} onChange={(e) => setName(e.target.value)} /></Field>
          <SetupField setup={setup} onChange={setSetup} sendsTelemetry={sendsTelemetry} />
          <FormError error={invite.error} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={onClose}>Cancel</Button>
            <Button type="submit" variant="primary" disabled={!email.trim() || invite.isPending}>Invite</Button>
          </div>
        </form>
      )}
    </Dialog>
  );
}

const outcomeText: Record<string, string> = { invite: "invite", update: "change", unchanged: "no change", error: "error" };

// Docs: People, import from a file. The file is checked first; nothing is
// written while a row has an error.
function ImportDialog({ onClose }: { onClose: () => void }) {
  const me = useMe();
  // Without a mail server nothing is emailed: People shows each person's link instead.
  const noMail = !me.mail_server;
  const [file, setFile] = useState<File | null>(null);
  const [wantInvites, setSendInvites] = useState(true);
  const sendInvites = wantInvites && !noMail;
  const [setup, setSetup, sendsTelemetry] = useSetup();
  // Columns of a directory's export read as an attribute, such as Org Unit Path as team.
  const [columns, setColumns] = useState<Record<string, string>>({});
  const preview = useQuery({
    queryKey: ["people-import-preview", file?.name, file?.size, file?.lastModified, columns],
    enabled: file !== null,
    staleTime: Infinity,
    retry: false,
    placeholderData: (previous) => previous,
    queryFn: async () => {
      if (!file) throw new Error("Choose a file first.");
      const csv = await file.text();
      return { csv, read: await api.importPeople({ csv, preview: true, send_invites: false, columns }) };
    },
  });
  const save = useMutation({
    mutationFn: () => {
      if (!preview.data) throw new Error("Choose a file first.");
      return api.importPeople({ csv: preview.data.csv, preview: false, send_invites: sendInvites, setup, columns });
    },
    onSuccess: async (done) => {
      await refreshAll();
      // People added without an invite are not "invited": People offers to send theirs.
      notify(sendInvites ? `${String(done.invited)} invited, ${String(done.updated)} changed${done.uninvited ? `, ${counted(done.invites_sent, "invite")} sent in all` : ""}` : `${String(done.invited)} added without an invite, ${String(done.updated)} changed`);
      onClose();
    },
  });
  const read = preview.data?.read;
  // The invites an import sends: the new people's and those in the file never sent one.
  const invites = read ? read.invited + read.uninvited : 0;
  return (
    <Dialog wide open onOpenChange={(o) => { if (!o) onClose(); }} title="Import people" description="A CSV file with a header row: email, and any of name, role, other_ids and attribute names such as team or department. A directory's user export works too, such as Google Workspace's or Microsoft Entra's. With no role, a person joins as an agent manager: they see only their own agents' usage and what it costs.">
      <div className="flex flex-col gap-4">
        <FileDrop file={file} onFile={setFile} />
        <pre className="overflow-x-auto rounded-md bg-hover px-3 py-2 font-mono text-caption text-ink-soft ring-1 ring-inset ring-line">{"email,name,role,team,department,other_ids\nmei@example.com,Mei Lin,,data,product,mei-gh\narjun@example.com,Arjun Rao,org manager,web,product,arjun-gh"}</pre>
        {preview.isFetching ? <Loading /> : null}
        <FormError error={preview.error} />
        {read ? <ImportPreview read={read} sendInvites={sendInvites} columns={columns} onColumns={setColumns} /> : null}
        {noMail ? (
          <p className="text-small text-ink-soft">No email goes out: this service has no mail server. Once imported, Show link on People gives each new person their invite page; signing in needs a mail server (TC_SMTP_URL), or a link that whoever runs the service prints with tokencontroller sign-in-link.</p>
        ) : (
          <>
            <CheckField checked={sendInvites} onCheckedChange={setSendInvites} label={read?.uninvited ? "Email an invite to each new person and to everyone in the file not invited yet" : "Email each new person an invite"} />
            {sendInvites ? <SetupField setup={setup} onChange={setSetup} sendsTelemetry={sendsTelemetry} /> : null}
          </>
        )}
        <FormError error={save.error} />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          {/* The count of mails is on the button, as Invite all asks "Send 200 invites" (onboarding round 9). */}
          <Button variant="primary" disabled={!read || read.errors > 0 || save.isPending || preview.isFetching} onClick={() => save.mutate()}>{sendInvites && invites ? `Import and send ${counted(invites, "invite")}` : "Import"}</Button>
        </div>
      </div>
    </Dialog>
  );
}

function ImportPreview({ read, sendInvites, columns, onColumns }: { read: PeopleImported; sendInvites: boolean; columns: Record<string, string>; onColumns: (columns: Record<string, string>) => void }) {
  const messages = (n: number) => counted(n, "message");
  return (
    <div className="flex flex-col gap-3">
      <p className="text-small text-ink-soft">
        {sendInvites ? `${String(read.invited)} to invite, ${String(read.updated)} to change.` : `${String(read.invited)} to add without an invite, ${String(read.updated)} to change.`}
        {read.uninvited ? ` ${String(read.uninvited)} in the file ${read.uninvited === 1 ? "was" : "were"} never sent an invite.` : ""}
        {read.new_values.length ? ` New values: ${read.new_values.join(", ")}.` : ""}
        {read.inactive ? ` ${String(read.inactive)} suspended or disabled in the directory ${read.inactive === 1 ? "is" : "are"} left out.` : ""}
        {read.moves ? ` ${messages(read.moves)} on no person will move to the people in the file.` : ""}
        {read.stay_claimed ? ` ${messages(read.stay_claimed)} claimed through the shared token ${read.stay_claimed === 1 ? "stays" : "stay"} on no person: whoever ${read.stay_claimed === 1 ? "it names has" : "they name have"} a token of their own.` : ""}
        {read.stay_before_cutoff ? ` ${messages(read.stay_before_cutoff)} dated before the cutoff ${read.stay_before_cutoff === 1 ? "stays" : "stay"} on no person.` : ""}
      </p>
      {read.left_out_columns.length || Object.keys(columns).length ? <ColumnsReadAs left={read.left_out_columns} columns={columns} onColumns={onColumns} /> : null}
      {read.errors ? <Note tone="exception">{`${String(read.errors)} ${read.errors === 1 ? "row has" : "rows have"} an error. Fix the file and choose it again; nothing is imported until then.`}</Note> : null}
      <div className="max-h-72 overflow-y-auto rounded-md ring-1 ring-inset ring-line [&_.tc-table-wrap]:mx-0">
        <DataTable
          caption="Rows in the file"
          rows={read.rows}
          rowKey={(r) => String(r.line)}
          columns={[
            { key: "line", header: "Line", wide: true, cell: (r) => <span className="num text-muted">{r.line}</span> },
            {
              key: "email",
              header: "Person",
              cell: (r) => (
                <span className="inline-flex min-w-0 flex-col">
                  {r.name ? <span>{r.name}</span> : null}
                  <span className={r.name ? "text-caption text-muted [overflow-wrap:anywhere]" : "[overflow-wrap:anywhere]"}>{r.email}</span>
                  <span className="text-caption text-muted">{[roleLabel[r.role], r.other_ids.length ? `other ids: ${r.other_ids.join(", ")}` : ""].filter(Boolean).join(" · ")}</span>
                  {r.moves ? <span className="text-caption text-ink-soft">{`${messages(r.moves)} from no person ${r.moves === 1 ? "moves" : "move"} here`}</span> : null}
                  {r.stays ? <span className="text-caption text-muted">{`${messages(r.stays)} naming them ${r.stays === 1 ? "stays" : "stay"} on no person`}</span> : null}
                  {r.error ? <span className="text-caption text-exception">{r.error}</span> : null}
                </span>
              ),
            },
            { key: "attributes", header: "Attributes", wide: true, cell: (r) => <span className="text-ink-soft">{Object.keys(r.attributes).length ? describeFilter(r.attributes) : ""}</span> },
            { key: "outcome", header: "", align: "right", cell: (r) => <Badge tone={r.outcome === "error" ? "exception" : r.outcome === "invite" ? "accent" : "neutral"}>{r.outcome === "invite" && !sendInvites ? "add" : (outcomeText[r.outcome] ?? r.outcome)}</Badge> },
          ]}
        />
      </div>
    </div>
  );
}

/**
 * The columns of a directory's export that are no attribute name: each can
 * be read as one, such as Org Unit Path as team, whose /Engineering/Data is
 * read as Data. The preview runs again with the choice.
 */
function ColumnsReadAs({ left, columns, onColumns }: { left: string[]; columns: Record<string, string>; onColumns: (columns: Record<string, string>) => void }) {
  const names = useAttributes();
  const attributes = (names.data ?? []).map((n) => n.name);
  const shown = [...new Set([...Object.keys(columns), ...left])];
  const set = (column: string, attribute: string) => {
    const others = Object.entries(columns).filter(([c]) => c !== column);
    onColumns(Object.fromEntries(attribute ? [...others, [column, attribute]] : others));
  };
  return (
    <div className="flex flex-col gap-2">
      <p className="text-small text-ink-soft">{left.length ? `Left out, no attribute names: ${left.join(", ")}. Read one as an attribute below, or add its name under Attributes first.` : "Columns read as an attribute:"}</p>
      <div className="grid gap-2 sm:grid-cols-2">
        {shown.map((column) => (
          <Field key={column} label={`Read ${column} as`} hint={column === "org unit path" ? "A path such as /Engineering/Data is read as its last part, Data." : undefined}>
            <Select value={columns[column] ?? ""} onChange={(e) => set(column, e.target.value)}>
              <option value="">Leave it out</option>
              {attributes.map((a) => <option key={a} value={a}>{a}</option>)}
            </Select>
          </Field>
        ))}
      </div>
    </div>
  );
}

// Docs: People, spend on no person and ids that named someone. Telemetry
// that named no member waits on no person with the ids it carried; giving a
// member one of them moves it. Ids that named a member are claims nobody
// checked, except those a Claude apps gateway stamped and relayed with a
// gateway token.
function TelemetryIds() {
  const telemetry = useQuery({ queryKey: ["telemetry-people"], queryFn: api.telemetryPeople });
  if (!telemetry.data) return null;
  return (
    <>
      <NoPerson data={telemetry.data} />
      <Claims data={telemetry.data} />
      <TokenMismatches data={telemetry.data} />
    </>
  );
}

// Docs: People, spend on no person. A line at the top of People, so the
// spend is seen without scrolling past every member.
function NoPersonSummary() {
  const telemetry = useQuery({ queryKey: ["telemetry-people"], queryFn: api.telemetryPeople });
  const data = telemetry.data;
  if (!data?.no_person_messages) return null;
  return (
    <Note tone="exception">
      {`${counted(data.no_person_messages, "message")}, `}
      <SpendCost cost={data.no_person_cost} messages={data.no_person_messages} notPriced={data.no_person_not_priced} currency={data.currency} inline />
      {", on no person. "}
      <a className="text-accent hover:underline" href="#no-person">Say whose they are</a>
    </Note>
  );
}

function NoPerson({ data }: { data: TelemetryPeople }) {
  const noId = data.no_id;
  const personName = usePersonName();
  return (
    <Section
      id="no-person"
      title="Spend on no person"
      flush
      badge={data.no_person_messages ? <Badge tone="exception">{counted(data.no_person_messages, "message")}</Badge> : undefined}
      hint="Telemetry whose agent named no member. Say whose an id is, and the messages that carry it move to them, also to someone with a token of their own: that is your choice, which the shared token cannot make. An id claimed through the shared token that names someone with a token of their own stays here until you say so. So does an id a gateway relays that its sign-in did not set, such as enduser.id. Check that machine for their token file, or relay a Claude apps gateway with a gateway token."
    >
      {data.no_person_messages ? (
        <p className="px-5 pb-3 text-small text-ink-soft">
          <SpendCost cost={data.no_person_cost} messages={data.no_person_messages} notPriced={data.no_person_not_priced} currency={data.currency} inline /> on no person.
        </p>
      ) : (
        <p className="px-5 pb-4 text-small text-muted">Every message names a member.</p>
      )}
      {data.no_person.length ? <MemberList /> : null}
      {data.no_person.length ? (
        <DataTable
          caption="Ids on no person"
          pageSize={PAGE}
          stack
          rows={data.no_person}
          rowKey={(u) => `${u.attribute}=${u.id}`}
          columns={[
            // "Whose is it?" sits under the id, so the table fits its card at 1280 px (onboarding round 9).
            {
              key: "id",
              header: "Id",
              cell: (u) => (
                <span className="inline-flex min-w-0 flex-col items-end gap-1 sm:items-start">
                  <span className="font-medium [overflow-wrap:anywhere]">{u.id}</span>
                  <span className="text-caption text-muted">{u.attribute}</span>
                  {u.also.length ? <span className="text-caption text-muted [overflow-wrap:anywhere]">{`also sent ${u.also.join(", ")}`}</span> : null}
                  {u.claims_token_holder ? <Badge tone="exception">{u.claim_through_gateway ? "claimed through the gateway token, not its sign-in" : "claimed through the shared token"}</Badge> : null}
                  {u.claims_token_holder ? <span className="text-caption text-muted">{`${personName(u.claims_token_holder)} has a token of their own, so only you can say these are theirs.`}</span> : null}
                  <ThisIs unmatched={u} />
                </span>
              ),
            },
            { key: "messages", header: "Messages", align: "right", cell: (u) => u.messages },
            { key: "cost", header: "Cost", align: "right", cell: (u) => <SpendCost cost={u.cost} messages={u.messages} notPriced={u.not_priced} currency={data.currency} /> },
            { key: "hosts", header: "Machines", wide: true, cell: (u) => <span className="text-ink-soft [overflow-wrap:anywhere]">{u.hosts.join(", ") || "not named"}</span> },
            { key: "last", header: "Last", wide: true, cell: (u) => <span className="text-muted">{formatDate(u.last_at)}</span> },
          ]}
        />
      ) : null}
      {noId.length ? (
        <>
          <p className="px-5 pb-3 pt-4 text-small text-ink-soft">
            Sent with no id at all, so nothing says whose they are. Give that machine an organization token for one person under Settings, or set its person's email for the agent; messages from then on are theirs. These stay on no person.
          </p>
          <DataTable
            caption="Messages with no id"
          pageSize={PAGE}
            stack
            rows={noId}
            rowKey={(n: NoIdSpend) => `${n.agent}@${n.host ?? ""}`}
            columns={[
              { key: "agent", header: "Agent", cell: (n: NoIdSpend) => <span className="inline-flex flex-col items-end sm:items-start"><span className="font-medium">{n.agent}</span><span className="text-caption text-muted">no id</span></span> },
              { key: "host", header: "Machine", cell: (n: NoIdSpend) => <span className="text-ink-soft">{n.host ?? "not named"}</span> },
              { key: "messages", header: "Messages", align: "right", cell: (n: NoIdSpend) => n.messages },
              { key: "sessions", header: "Sessions", align: "right", wide: true, cell: (n: NoIdSpend) => n.sessions },
              { key: "cost", header: "Cost", align: "right", cell: (n: NoIdSpend) => <SpendCost cost={n.cost} messages={n.messages} notPriced={n.not_priced} currency={data.currency} /> },
              { key: "last", header: "Last", wide: true, cell: (n: NoIdSpend) => <span className="text-muted">{formatDate(n.last_at)}</span> },
            ]}
          />
        </>
      ) : null}
    </Section>
  );
}

/** The member a typed name or email picks: exact first, else the only one whose name or email holds it. */
function pick(people: Member[], typed: string): Member | undefined {
  const text = typed.trim().toLowerCase();
  if (!text) return undefined;
  const exact = people.find((p) => p.email.toLowerCase() === text || displayName(p).toLowerCase() === text);
  if (exact) return exact;
  const holding = people.filter((p) => p.email.toLowerCase().includes(text) || displayName(p).toLowerCase().includes(text));
  return holding.length === 1 ? holding[0] : undefined;
}

/** Every member by email with their name, for the typeahead of each "Whose is it?". */
function MemberList() {
  const people = usePeople();
  return (
    <datalist id="people-list">
      {(people.data ?? []).filter((p) => p.status !== "removed").map((p) => <option key={p.id} value={p.email}>{displayName(p)}</option>)}
    </datalist>
  );
}

/**
 * Picks the member an id belongs to, by typing a name or email: the messages
 * that carry it move to them, also to someone with a token of their own, and
 * the id joins their other ids. The toast counts what moved.
 */
function ThisIs({ unmatched }: { unmatched: UnmatchedId }) {
  const people = usePeople();
  const [typed, setTyped] = useState(unmatched.claims_token_holder ?? "");
  const chosen = pick((people.data ?? []).filter((p) => p.status !== "removed"), typed);
  const save = useMutation({
    mutationFn: () => {
      if (!chosen) throw new Error("Type a member's name or email first.");
      return api.thisIs({ attribute: unmatched.attribute, id: unmatched.id, person_id: chosen.id });
    },
    onSuccess: async (done) => {
      await refreshAll();
      const name = chosen ? displayName(chosen) : done.person;
      const stay = done.before_cutoff ? ` ${counted(done.before_cutoff, "message")} dated before the cutoff ${done.before_cutoff === 1 ? "stays" : "stay"}.` : "";
      notify(done.moved ? `${counted(done.moved, "message")} moved to ${name}` : `Nothing moved to ${name}`, stay.trim() || undefined);
    },
  });
  return (
    <span className="inline-flex flex-wrap items-center justify-end gap-2 sm:justify-start">
      <Input type="search" list="people-list" aria-label={`Whose is ${unmatched.id}`} placeholder="Whose is it?" className="w-48" value={typed} onChange={(e) => setTyped(e.target.value)} />
      <Button size="sm" variant="primary" disabled={!chosen || save.isPending} onClick={() => save.mutate()}>{chosen ? `This is ${displayName(chosen)}` : "This is…"}</Button>
      {save.error ? <FormError error={save.error} /> : null}
    </span>
  );
}

// Docs: People, a token for one person whose agent named someone else. The
// token decides; the id points at a shared token or a copied settings file.
function TokenMismatches({ data }: { data: TelemetryPeople }) {
  const personName = usePersonName();
  if (!data.token_mismatches.length) return null;
  return (
    <Section
      title="Tokens for one person that named someone else"
      flush
      hint="These messages came with an organization token made for one person, so they stay on that person, but the agent sent another member's id. Check whether the token or the settings file was copied to someone else's machine."
    >
      <DataTable
        caption="Tokens for one person that named someone else"
          pageSize={PAGE}
        stack
        rows={data.token_mismatches}
        rowKey={(m) => `${m.person}:${m.attribute}=${m.id}`}
        columns={[
          { key: "person", header: "Token's person", cell: (m) => <span className="font-medium">{personName(m.person)}</span> },
          { key: "id", header: "Id the agent sent", cell: (m) => <span className="inline-flex flex-col items-end sm:items-start"><span>{m.id}</span><span className="text-caption text-muted">{`${m.attribute}, names ${personName(m.names)}`}</span></span> },
          { key: "messages", header: "Messages", align: "right", wide: true, cell: (m) => m.messages },
          { key: "hosts", header: "Machines", cell: (m) => <span className="inline-flex items-center gap-2"><Badge tone="exception">check</Badge><span className="text-ink-soft">{m.hosts.length ? `${String(m.hosts.length)}: ${m.hosts.join(", ")}` : "not named"}</span></span> },
        ]}
      />
    </Section>
  );
}

function Claims({ data }: { data: TelemetryPeople }) {
  const personName = usePersonName();
  return (
    <Section
      title="Ids that named someone"
      flush
      hint="Anyone with the organization token can send any id, so nobody checked these; that is how a shared token works. An id from several machines is marked: one person on two laptops is fine, a laptop claiming a colleague is not. For proof, give them an organization token of their own under Settings. Ids a Claude apps gateway relayed with a gateway token come from its sign-in."
    >
      <DataTable
        caption="Ids that named someone"
          pageSize={PAGE}
        stack
        rows={data.claimed}
        rowKey={(c) => `${c.person}:${c.attribute}=${c.id}:${String(c.through_gateway)}`}
        empty="No telemetry named anyone by an id yet."
        columns={[
          { key: "person", header: "Person", cell: (c) => <span className="font-medium">{personName(c.person)}</span> },
          { key: "id", header: "Id", cell: (c) => <span className="inline-flex flex-col items-end sm:items-start"><span>{c.id}</span><span className="text-caption text-muted">{c.attribute}</span></span> },
          { key: "messages", header: "Messages", align: "right", wide: true, cell: (c) => c.messages },
          // Neutral unless something may be wrong (onboarding round 8): one id from several machines is marked, one machine or none is just shown.
          { key: "hosts", header: "Machines", cell: (c) => <span className="inline-flex items-center gap-2">{c.through_gateway ? <Badge tone="accent">gateway sign-in</Badge> : c.hosts.length > 1 ? <Badge tone="exception">several machines</Badge> : null}<span className="text-ink-soft">{c.hosts.length > 1 ? `${String(c.hosts.length)}: ${c.hosts.join(", ")}` : (c.hosts[0] ?? "no machine name sent")}</span></span> },
        ]}
      />
    </Section>
  );
}
