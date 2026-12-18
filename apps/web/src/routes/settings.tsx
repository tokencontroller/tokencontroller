import { useMutation, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import type { ApiToken, ApiTokenKind } from "@/api/contract";
import { api } from "@/api/endpoints";
import { EnterpriseSettings } from "@/components/enterprise-settings";
import { Button } from "@/components/ui/button";
import { Loading, Note, PageHeader, Section } from "@/components/ui/display";
import { Badge } from "@/components/ui/badge";
import { Dialog } from "@/components/ui/dialog";
import { Field, FormError, Input, Select, SettingRow, Textarea } from "@/components/ui/form";
import { Switch } from "@/components/ui/switch";
import { Segmented } from "@/components/ui/tabs";
import { DataTable } from "@/components/ui/table";
import { notify } from "@/components/ui/toast";
import { additions } from "@/lib/additions";
import { downloadFile, parseCsv, toCsv } from "@/lib/csv";
import { displayName, formatDateTime } from "@/lib/format";
import { refreshAll, useMe, usePeople, usePersonName } from "@/lib/queries";
import { hasRole } from "@/lib/roles";

const tokenKinds: { kind: ApiTokenKind; label: string; hint: string; orgManager?: boolean }[] = [
  { kind: "service", label: "Service token: CI and automation report as you", hint: "Starts with tc_svc_. Token entries sent with it are yours." },
  { kind: "read", label: "Read token: reads what you may view", hint: "Starts with tc_read_. For reports and scripts that only read." },
  { kind: "organization", label: "Organization token: telemetry from every agent", hint: "Starts with tc_org_. Agents push telemetry with it, for example from Claude Code's managed settings. Each message lands on the member the agent names, or on no person.", orgManager: true },
];

// Docs: Organizations; Roles (the person of a message). The organization's
// settings, API tokens and the raw export of the log.
export function SettingsPage(): ReactNode {
  const me = useMe();
  const orgManager = hasRole(me.person, "org_manager");
  return (
    <>
      <PageHeader title="Settings" />
      {orgManager ? <OrganizationSettings /> : null}
      {orgManager && additions.parts.SettingsPlan ? <additions.parts.SettingsPlan /> : null}
      <ApiTokens />
      {orgManager ? <RawExport /> : null}
      {orgManager ? <EnterpriseSettings /> : null}
    </>
  );
}

function OrganizationSettings() {
  const me = useMe();
  const org = me.organization;
  const [name, setName] = useState(org.name);
  const [currency, setCurrency] = useState(org.reporting_currency);
  const [domains, setDomains] = useState(org.sign_in_domains.join(", "));
  const save = useMutation({
    mutationFn: () => api.updateOrganization({ name, reporting_currency: currency.toUpperCase(), sign_in_domains: domains.split(/[\s,]+/).filter(Boolean) }),
    onSuccess: async () => {
      await refreshAll();
      notify("Saved");
    },
  });
  const approval = useMutation({
    mutationFn: (on: boolean) => api.updateOrganization({ approval: on }),
    onSuccess: async (o) => {
      await refreshAll();
      notify(o.approval ? "Approval is on" : "Approval is off");
    },
  });
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate();
      }}
    >
      <Section
        title="Organization"
        footer={
          <>
            <FormError error={save.error} />
            <Button type="submit" variant="primary" disabled={save.isPending}>Save changes</Button>
          </>
        }
      >
        <SettingRow label="Name" htmlFor="org-name">
          <Input id="org-name" aria-label="Name" value={name} onChange={(e) => setName(e.target.value)} />
        </SettingRow>
        <SettingRow label="Reporting currency" htmlFor="org-currency" description="Reports show cost in it.">
          <Input id="org-currency" aria-label="Reporting currency" className="w-28" value={currency} onChange={(e) => setCurrency(e.target.value)} />
        </SettingRow>
        <SettingRow label="Sign-in domains" htmlFor="org-domains" description="Empty: any.">
          <Input id="org-domains" aria-label="Sign-in domains" value={domains} onChange={(e) => setDomains(e.target.value)} />
        </SettingRow>
        <SettingRow label="Submissions need approval" description="A people manager approves each submission.">
          <Switch checked={org.approval} onCheckedChange={(on) => approval.mutate(on)} label="Submissions need approval" />
          <FormError error={approval.error} />
        </SettingRow>
      </Section>
    </form>
  );
}

function ApiTokens() {
  const me = useMe();
  const tokens = useQuery({ queryKey: ["api-tokens"], queryFn: api.apiTokens });
  // Revoked tokens a machine still sends: each use is refused, and the agent may show nothing.
  const refused = useQuery({ queryKey: ["api-tokens", "refused"], queryFn: api.refusedApiTokens });
  const personName = usePersonName();
  const [kind, setKind] = useState<ApiTokenKind>("service");
  const [name, setName] = useState("");
  // An organization token for one person: their telemetry is theirs by the token.
  // "gateway": a token only a Claude apps gateway holds, whose sign-in names the person.
  const [forPerson, setForPerson] = useState("");
  const people = usePeople();
  const [created, setCreated] = useState<{ token: string; kind: ApiTokenKind; gateway: boolean } | null>(null);
  const [open, setOpen] = useState(false);
  const create = useMutation({
    mutationFn: () => api.createApiToken(kind, name, kind === "organization" && forPerson && forPerson !== "gateway" ? forPerson : undefined, kind === "organization" && forPerson === "gateway"),
    onSuccess: async (t) => {
      await refreshAll();
      setCreated({ token: t.token, kind, gateway: t.gateway });
      setName("");
      setForPerson("");
      setOpen(false);
    },
  });
  const orgManager = hasRole(me.person, "org_manager");
  // With a token for each of hundreds of people: find one, or see whose was never used (not rolled out yet).
  const [search, setSearch] = useState("");
  const [neverUsed, setNeverUsed] = useState(false);
  const words = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const shown = (tokens.data ?? []).filter((t) => {
    if (neverUsed && t.last_used_at) return false;
    const text = [t.name, t.kind, t.shown_prefix, personName(t.person_id)].join(" ").toLowerCase();
    return words.every((w) => text.includes(w));
  });
  // Asked first: a revoked token stops whatever sends with it.
  const [revoking, setRevoking] = useState<ApiToken | null>(null);
  const revoke = useMutation({
    mutationFn: api.revokeApiToken,
    onSuccess: async () => {
      await refreshAll();
      setRevoking(null);
      notify("Revoked");
    },
  });
  return (
    <Section
      title="API tokens"
      flush
      hint="Messages sent with a service token have the token's person: whoever created it."
      actions={
        <span className="inline-flex gap-2">
          {hasRole(me.person, "org_manager") ? <PersonTokens /> : null}
          <Button size="sm" onClick={() => setOpen(true)}>Create a token</Button>
        </span>
      }
    >
      {created ? (
        <div className="px-5 [&>*]:mb-3">
          <Note>Store it now; it is never shown again: <code className="break-all">{created.token}</code></Note>
          {created.kind === "organization" ? (created.gateway ? <GatewaySettings /> : <AgentSettings token={created.token} />) : null}
        </div>
      ) : null}
      {!tokens.data ? (
        <div className="px-5 pb-5"><Loading /></div>
      ) : (
        <>
        {tokens.data.length ? (
          <div className="flex flex-wrap items-center gap-2 px-5 pb-3">
            <Input type="search" aria-label="Search tokens" placeholder="Search name, person" className="w-56" value={search} onChange={(e) => setSearch(e.target.value)} />
            <Select aria-label="Show tokens" className="w-44" value={neverUsed ? "never" : "all"} onChange={(e) => setNeverUsed(e.target.value === "never")}>
              <option value="all">All tokens</option>
              <option value="never">Never used</option>
            </Select>
            {search || neverUsed ? <span className="text-caption text-muted">{`${String(shown.length)} of ${String(tokens.data.length)}`}</span> : null}
          </div>
        ) : null}
        {refused.data?.length ? (
          <div className="px-5">
            <Note tone="exception">
              <span className="font-medium">Revoked, still sent.</span> Each use is refused, and the agent may show nothing. Remove the token from the machine's settings or token file.
              <ul aria-label="Revoked, still sent" className="mt-1">
                {refused.data.map((t) => (
                  <li key={t.id}>{`${t.name} · ${t.gateway ? "Claude apps gateway" : t.kind === "organization" && !t.pins_person ? "Everyone" : personName(t.person_id)} · `}<span className="font-mono text-caption">{t.shown_prefix}</span>{` · last refused use ${formatDateTime(t.last_refused_at)}`}</li>
                ))}
              </ul>
            </Note>
          </div>
        ) : null}
        <DataTable
          caption="API tokens"
          stack
          rows={shown}
          rowKey={(t) => t.id}
          empty={tokens.data.length ? "No token matches." : "No API tokens."}
          columns={[
            { key: "name", header: "Name", cell: (t) => <span className="font-medium">{t.name}</span> },
            { key: "kind", header: "Access", cell: (t) => <span className="inline-flex gap-1"><Badge>{t.kind}</Badge>{t.pins_person ? <Badge tone="accent">one person</Badge> : null}{t.gateway ? <Badge tone="accent">gateway</Badge> : null}</span> },
            // An organization token for everyone is nobody's: each message lands on the member the agent names, or the gateway signed in.
            { key: "person", header: "Person", cell: (t) => (t.kind === "organization" && !t.pins_person ? <span className="inline-flex flex-col items-end sm:items-start">{t.gateway ? "Whoever the gateway signed in" : "Everyone"}<span className="text-caption text-muted">made by {personName(t.person_id)}</span></span> : personName(t.person_id)) },
            { key: "prefix", header: "Starts with", wide: true, cell: (t) => <span className="font-mono text-caption text-muted">{t.shown_prefix}</span> },
            { key: "used", header: "Last used", wide: true, cell: (t) => <span className="text-muted">{t.last_used_at ? formatDateTime(t.last_used_at) : "never"}</span> },
            // An organization token, also one made for you, is the org manager's to revoke.
            { key: "act", header: "", align: "right", cell: (t) => (orgManager || t.kind !== "organization" ? <Button size="sm" variant="danger" onClick={() => setRevoking(t)}>Revoke</Button> : <span className="text-caption text-muted">Your org manager revokes it</span>) },
          ]}
        />
        </>
      )}
      <Dialog
        open={revoking !== null}
        onOpenChange={(next) => {
          if (!next) {
            setRevoking(null);
            revoke.reset();
          }
        }}
        title={`Revoke ${revoking?.name ?? "the token"}?`}
        description={revoking ? revokeEffect(revoking, personName(revoking.person_id)) : undefined}
      >
        <div className="flex flex-col gap-4">
          <FormError error={revoke.error} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setRevoking(null)}>Cancel</Button>
            <Button variant="danger" disabled={revoke.isPending} onClick={() => revoking && revoke.mutate(revoking.id)}>Revoke</Button>
          </div>
        </div>
      </Dialog>
      <Dialog open={open} onOpenChange={setOpen} title="Create a token" description="It is shown once, right after you create it.">
        <form
          className="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            create.mutate();
          }}
        >
          <Field label="Access" hint={tokenKinds.find((k) => k.kind === kind)?.hint}>
            <Select value={kind} onChange={(e) => setKind(e.target.value as ApiTokenKind)}>
              {tokenKinds.filter((k) => !k.orgManager || hasRole(me.person, "org_manager")).map((k) => <option key={k.kind} value={k.kind}>{k.label}</option>)}
            </Select>
          </Field>
          {kind === "organization" ? (
            <Field label="For" hint={forPerson === "gateway" ? "A Claude apps gateway is a server your IT may run so people sign in to Claude Code with your company's single sign-on. Only the gateway holds this token, in gateway.yaml, and relays its signed-in sessions with it. The email its sign-in stamps names the person, also someone with a token of their own. Never put it on a machine." : "A token for one person puts everything sent with it on them, whatever the agent claims. Put it on their machine instead of the shared one. A Claude apps gateway is a server your IT may run for signing in to Claude Code with single sign-on: choose it only if you have one, else Everyone."}>
              <Select value={forPerson} onChange={(e) => setForPerson(e.target.value)}>
                <option value="">Everyone: each message is the member the agent names</option>
                <option value="gateway">A Claude apps gateway: its sign-in names the person</option>
                {(people.data ?? []).map((p) => <option key={p.id} value={p.id}>{`Only ${displayName(p)}`}</option>)}
              </Select>
            </Field>
          ) : null}
          <Field label="Token name"><Input value={name} onChange={(e) => setName(e.target.value)} /></Field>
          <FormError error={create.error} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setOpen(false)}>Cancel</Button>
            <Button type="submit" variant="primary" disabled={create.isPending}>Create a token</Button>
          </div>
        </form>
      </Dialog>
    </Section>
  );
}

/** What stops when a token is revoked. It cannot be undone. */
function revokeEffect(token: ApiToken, person: string): string {
  if (token.kind === "organization") {
    if (token.gateway) return "Telemetry your Claude apps gateway relays stops arriving until gateway.yaml gets a new token. It cannot be undone.";
    return token.pins_person
      ? `Telemetry from ${person}'s agents stops arriving until their machine gets a new token. It cannot be undone.`
      : "Telemetry from every agent that sends with it stops arriving. It cannot be undone.";
  }
  if (token.kind === "cli") return "That machine is signed out of tc. It cannot be undone.";
  return "Anything that sends or reads with it is refused from now on. It cannot be undone.";
}

type Agent = "claude-code" | "codex" | "copilot" | "gemini";

// Docs: Telemetry push, settings by agent. The docs' block for each agent
// with the new organization token and this service's address filled in;
// keep each in step with its section of collect/telemetry.md.
function agentSettings(agent: Agent, token: string): { text: string; where: string; anchor: string } {
  const ingest = `${window.location.origin}/api/v1/ingest/otlp`;
  switch (agent) {
    case "claude-code":
      return {
        text: JSON.stringify(
          {
            env: {
              CLAUDE_CODE_ENABLE_TELEMETRY: "1",
              OTEL_METRICS_EXPORTER: "otlp",
              OTEL_LOGS_EXPORTER: "otlp",
              OTEL_EXPORTER_OTLP_PROTOCOL: "http/protobuf",
              OTEL_EXPORTER_OTLP_ENDPOINT: ingest,
              OTEL_EXPORTER_OTLP_HEADERS: `Authorization=Bearer ${token}`,
              OTEL_METRICS_INCLUDE_REPOSITORY: "true",
            },
          },
          null,
          2,
        ),
        // Anthropic's Monitoring page: an Enterprise Admin Console OTLP endpoint wins over this, even in managed settings.
        where: "Paste this under claude.ai Organization settings, Claude Code, Managed settings. To try it first, put it in one person's ~/.claude/settings.json. On Claude Enterprise, an OTLP endpoint set in the Admin Console under Telemetry & updates wins over this one: change that field there.",
        anchor: "claude-code",
      };
    case "codex":
      return {
        text: ["[otel]", "log_user_prompt = false", "exporter = { otlp-http = {", `  endpoint = "${ingest}/v1/logs",`, '  protocol = "binary",', `  headers = { "Authorization" = "Bearer ${token}" }`, "}}"].join("\n"),
        where: "Put this in /etc/codex/requirements.toml on each machine, where nobody can change it, or in one person's ~/.codex/config.toml to try it first.",
        anchor: "codex",
      };
    case "copilot":
      return {
        text: [`OTEL_EXPORTER_OTLP_ENDPOINT=${ingest}`, `OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer ${token}"`].join("\n"),
        where: "Set these in each machine's environment, for example through device management. Setting the endpoint switches Copilot CLI's telemetry on. To enforce it and name each person, use managed settings with the helper script.",
        anchor: "copilot-cli",
      };
    case "gemini":
      return {
        text: ["GEMINI_TELEMETRY_ENABLED=true", `GEMINI_TELEMETRY_OTLP_ENDPOINT=${ingest}`, "GEMINI_TELEMETRY_OTLP_PROTOCOL=http", `GEMINI_TELEMETRY_OTLP_HEADERS="Authorization=Bearer ${token}"`, "GEMINI_TELEMETRY_LOG_PROMPTS=false"].join("\n"),
        where: "Set these in each machine's environment, or the same under telemetry in Gemini CLI's system settings.json. A person can switch them off.",
        anchor: "gemini-cli",
      };
  }
}

/** The settings that send each agent's telemetry with a new organization token. */
function AgentSettings({ token }: { token: string }) {
  const [agent, setAgent] = useState<Agent>("claude-code");
  const settings = agentSettings(agent, token);
  return (
    <div className="rounded-md border border-line p-3" role="group" aria-label="Agent settings">
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <Segmented<Agent>
          label="Agent"
          value={agent}
          onValueChange={setAgent}
          options={[
            { value: "claude-code", label: "Claude Code" },
            { value: "codex", label: "Codex" },
            { value: "copilot", label: "Copilot" },
            { value: "gemini", label: "Gemini" },
          ]}
        />
        <Button size="sm" onClick={() => void navigator.clipboard.writeText(settings.text).then(() => notify("Copied"))}>Copy</Button>
      </div>
      <p className="mb-2 text-small text-muted">
        {settings.where}{" "}
        <a className="text-accent hover:underline" href={`https://docs.tokencontroller.com/collect/telemetry/#${agent === "copilot" ? "copilot-per-person" : settings.anchor}`} target="_blank" rel="noreferrer">How</a>
      </p>
      <pre aria-label={`Settings for ${agent}`} className="overflow-x-auto rounded bg-hover p-3 font-mono text-caption">{settings.text}</pre>
      {/* Claude Code skips claude.ai's managed settings when it runs on a cloud (docs: Telemetry push, sending the person's email). */}
      {agent === "claude-code" ? (
        <p className="mt-2 text-small text-muted">
          On Bedrock, Agent Platform or Foundry, Claude Code skips claude.ai&apos;s settings: put this in a managed settings file on each machine instead, with the person&apos;s <code className="font-mono">enduser.id</code> in <code className="font-mono">OTEL_RESOURCE_ATTRIBUTES</code>, and on a regional Agent Platform endpoint or an Azure Data Zone also <code className="font-mono">cloud.region</code>, such as <code className="font-mono">enduser.id=…,cloud.region=eu</code>, or messages get the global price.{" "}
          <a className="text-accent hover:underline" href="https://docs.tokencontroller.com/collect/telemetry/#send-email" target="_blank" rel="noreferrer">How</a>
        </p>
      ) : null}
      {agent === "claude-code" ? (
        <p className="mt-2 text-small text-muted">
          Better on a cloud: a Claude apps gateway signs each person in with your identity provider and relays their telemetry, so nothing per person goes on any machine. Give it a token made for a Claude apps gateway instead of this one.{" "}
          <a className="text-accent hover:underline" href="https://docs.tokencontroller.com/collect/telemetry/#claude-apps-gateway" target="_blank" rel="noreferrer">How</a>
        </p>
      ) : null}
    </div>
  );
}

// Docs: Telemetry push, through a Claude apps gateway. The gateway.yaml
// destination with the new gateway token filled in. It stays in the
// gateway's configuration: on a machine it would let anyone claim anyone.
function GatewaySettings() {
  // The block names the token by an environment variable, as Anthropic's gateway docs do, so gateway.yaml can sit in git without it.
  const settings = [
    "telemetry:",
    "  forward_to:",
    `    - url: ${window.location.origin}/api/v1/ingest/otlp`,
    "      headers:",
    "        Authorization: Bearer ${TC_GATEWAY_TOKEN}",
    "      metrics: true",
    "      logs: true",
  ].join("\n");
  const insecure = window.location.protocol !== "https:";
  return (
    <div className="rounded-md border border-line p-3" role="group" aria-label="Claude apps gateway settings">
      <div className="mb-2 flex items-start justify-between gap-3">
        <span className="text-small text-muted">For your Claude apps gateway: add this to gateway.yaml, with listen.public_url set. Keep it there: never in a policy&apos;s env or on a machine.</span>
        <Button size="sm" onClick={() => void navigator.clipboard.writeText(settings).then(() => notify("Copied"))}>Copy</Button>
      </div>
      <pre className="overflow-x-auto rounded bg-hover p-3 font-mono text-caption">{settings}</pre>
      <p className="mt-2 text-small text-muted">
        Set <code className="font-mono">TC_GATEWAY_TOKEN</code> to the token above in the gateway&apos;s environment, such as from your secret store. The gateway fills it in when it starts and does not start without it.
      </p>
      {insecure ? (
        <p className="mt-2 text-small text-exception">
          The gateway sends telemetry only to an https:// address, and this one is {window.location.protocol.replace(":", "")}. Serve Token Controller over https and use that address.
        </p>
      ) : null}
    </div>
  );
}

/**
 * The emails in pasted text or a CSV file: the column named email, else
 * every cell that looks like an address.
 */
function emailsIn(text: string): string[] {
  const rows = parseCsv(text.replaceAll(";", ","));
  const header = rows[0]?.map((c) => c.trim().toLowerCase()) ?? [];
  const column = header.indexOf("email");
  const cells = column >= 0 ? rows.slice(1).map((r) => r[column] ?? "") : rows.flat();
  return [...new Set(cells.map((c) => c.trim()).filter((c) => /^[^\s@]+@[^\s@]+$/.test(c)))];
}

// Docs: Telemetry push, a token for one person. One organization token per
// member at once, as a file of email and token for device management.
function PersonTokens() {
  const [open, setOpen] = useState(false);
  const [who, setWho] = useState<"everyone" | "these">("everyone");
  const [text, setText] = useState("");
  const [name, setName] = useState("");
  const [done, setDone] = useState<{ count: number; skipped: number } | null>(null);
  const emails = who === "these" ? emailsIn(text) : null;
  const make = useMutation({
    mutationFn: () => api.createPersonTokens(emails, name),
    onSuccess: async (answer) => {
      await refreshAll();
      if (answer.created.length) {
        downloadFile("tokens-for-each-person.csv", toCsv(["email", "token"], answer.created.map((t) => [t.email, t.token]), "\n"));
      }
      setDone({ count: answer.created.length, skipped: answer.skipped.length });
    },
  });
  const close = (next: boolean) => {
    setOpen(next);
    if (!next) {
      setDone(null);
      setText("");
      make.reset();
    }
  };
  return (
    <>
      <Button size="sm" onClick={() => setOpen(true)}>Tokens for each person</Button>
      <Dialog open={open} onOpenChange={close} title="Tokens for each person" description="An organization token per member, for their machine. Everything sent with it is theirs.">
        {done ? (
          <div className="flex flex-col gap-4">
            <Note>{done.count ? `${String(done.count)} ${done.count === 1 ? "token is" : "tokens are"} in tokens-for-each-person.csv, with each person's email. Store the file now; the tokens are never shown again.` : "Nobody needed a token."}{done.skipped ? ` ${String(done.skipped)} ${done.skipped === 1 ? "person" : "people"} already had one.` : ""}</Note>
            <div className="flex justify-end"><Button variant="primary" onClick={() => close(false)}>Done</Button></div>
          </div>
        ) : (
          <form
            className="flex flex-col gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              make.mutate();
            }}
          >
            <Note>Claude Code through a Claude apps gateway needs no token per person: relay it with a token made for the gateway under Create a token. Its sign-in then names people who also have a token here, such as for Codex.</Note>
            <Field label="For" hint="Your device management tool can put each person's token on their machine from the file.">
              <Select value={who} onChange={(e) => setWho(e.target.value as "everyone" | "these")}>
                <option value="everyone">Everyone without a token of their own yet</option>
                <option value="these">These people</option>
              </Select>
            </Field>
            {who === "these" ? (
              <Field label="Emails" hint={`One per line, or paste a CSV file with an email column. ${String(emails?.length ?? 0)} found.`}>
                <Textarea aria-label="Emails" value={text} onChange={(e) => setText(e.target.value)} />
              </Field>
            ) : null}
            <Field label="Token name" hint="Empty: telemetry"><Input value={name} onChange={(e) => setName(e.target.value)} /></Field>
            <FormError error={make.error} />
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => close(false)}>Cancel</Button>
              <Button type="submit" variant="primary" disabled={make.isPending || (who === "these" && !emails?.length)}>Create and download</Button>
            </div>
          </form>
        )}
      </Dialog>
    </>
  );
}

function RawExport() {
  const get = useMutation({
    mutationFn: api.rawExport,
    onSuccess: (blob) => downloadFile("tokencontroller-log.zip", blob, "application/zip"),
  });
  return (
    <Section title="Raw export" hint="A reader folds it back to the same figures.">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <p className="text-small text-muted">The whole log as a zip of JSON files.</p>
        <Button onClick={() => get.mutate()} disabled={get.isPending}>Download the log</Button>
      </div>
      <FormError error={get.error} />
    </Section>
  );
}
