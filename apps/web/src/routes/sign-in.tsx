import { useMutation, useQuery } from "@tanstack/react-query";
import { getRouteApi, Link, useNavigate } from "@tanstack/react-router";
import { useEffect, useState, type ReactNode, type SubmitEvent } from "react";
import type { Manages, NewOrganization } from "@/api/contract";
import { API_PREFIX, ApiError, call } from "@/api/client";
import { api } from "@/api/endpoints";
import { Button, buttonClass } from "@/components/ui/button";
import { ErrorBox, Loading, Note } from "@/components/ui/display";
import { Field, FormError, Input, Select } from "@/components/ui/form";
import { additions } from "@/lib/additions";
import { meQuery, queryClient } from "@/lib/queries";

const signInRoute = getRouteApi("/sign-in");
const signUpRoute = getRouteApi("/signup");
const inviteRoute = getRouteApi("/i/$code");

function Frame({ title, lead, children }: { title: string; lead?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex min-h-dvh flex-col items-center justify-center bg-canvas px-4 py-10">
      <div className="w-full max-w-sm">
        <div className="mb-8 flex items-center justify-center gap-2.5">
          <img src="/logo-light-small.svg" width="32" height="32" alt="" className="logo-light size-8" />
          <img src="/logo-dark-small.svg" width="32" height="32" alt="" className="logo-dark size-8" />
          <span className="text-[18px] font-semibold tracking-[-0.015em] text-ink">Token Controller</span>
        </div>
        <div className="rounded-lg border border-line bg-surface p-7 shadow-card">
          <h1 className="text-title font-semibold">{title}</h1>
          {lead ? <p className="mt-1 text-small text-muted">{lead}</p> : null}
          <div className="mt-5">{children}</div>
        </div>
      </div>
    </div>
  );
}

/** The link the mock build would have mailed. */
interface MockMail {
  token: string;
  email: string;
  /** The "no account" mail's link to the sign-up form. */
  url?: string;
  /** Where the service's link page sends the browser. */
  start?: string;
}

/**
 * In mock mode there is no inbox, so the page offers the link it would have
 * sent. Like the service's link page, its button signs the browser in and
 * opens the start page.
 */
function MockLink() {
  const { data } = useQuery({
    queryKey: ["mock-link"],
    queryFn: () => call<MockMail | null>("GET", "/__mock/last-link"),
    enabled: Boolean(import.meta.env.VITE_API_MOCK),
  });
  if (!import.meta.env.VITE_API_MOCK || !data) return null;
  const open = async () => {
    if (data.url) {
      window.location.assign(data.url);
      return;
    }
    // The service answers with a redirect to the start page; the browser goes there itself.
    await fetch(`${API_PREFIX}/sign-in/link`, { method: "POST", body: new URLSearchParams({ token: data.token }), redirect: "manual", credentials: "include" });
    window.location.assign(data.start ?? "/");
  };
  return (
    <div className="mt-4 rounded-md border border-dashed border-line-strong p-3 text-caption text-muted">
      Example data: no email is sent.{" "}
      <button type="button" onClick={() => void open()} className="font-medium text-accent underline">
        Open the sign-in link
      </button>
    </div>
  );
}

/**
 * Waits for the link from the mail. Once the link signs this browser in, in
 * another tab, the page moves on by itself. A browser that was signed in
 * all along, such as an org manager trying an invite, stays here.
 */
function CheckYourEmail({ lead, onBack, noMailServer = false }: { lead: ReactNode; onBack: () => void; noMailServer?: boolean }) {
  const navigate = useNavigate();
  const signedIn = useQuery({ ...meQuery, refetchInterval: 3_000, refetchOnWindowFocus: true, retry: false });
  // Signed in after an answer that said "not signed in".
  const justSignedIn = signedIn.isSuccess && signedIn.errorUpdatedAt > 0;
  useEffect(() => {
    if (justSignedIn) void navigate({ to: "/", replace: true });
  }, [justSignedIn, navigate]);
  return (
    <Frame title={noMailServer ? "No email sent" : "Check your email"} lead={noMailServer ? undefined : lead}>
      {noMailServer ? (
        <div className="mb-4">
          <Note>
            This instance has no mail server, so no email was sent. If you are setting it up, the link for the first organization is in the service's log. Otherwise ask whoever runs it for a link: they run <code>tokencontroller sign-in-link</code> with your email. See <a className="text-accent underline" href="https://docs.tokencontroller.com/self-hosting/configuration#sign-in-without-mail">Sign-in without mail</a>.
          </Note>
        </div>
      ) : null}
      <button type="button" onClick={onBack} className="text-small font-medium text-accent hover:underline">
        Use another email
      </button>
      <MockLink />
    </Frame>
  );
}

/**
 * Other ways to sign in, such as the Enterprise plan's identity provider.
 * The open edition has none. Each button is a plain link: the service takes
 * it from there and comes back to the start page.
 */
function Providers() {
  const providers = useQuery({ queryKey: ["sign-in-providers"], queryFn: api.signInProviders, staleTime: Infinity, retry: false });
  if (!providers.data?.length) return null;
  return (
    <div className="mt-4 space-y-2">
      <p className="text-center text-caption text-muted">or</p>
      {providers.data.map((p) => (
        <a key={p.id} href={p.url} className={buttonClass("secondary", "md", "w-full")}>
          {p.label}
        </a>
      ))}
    </div>
  );
}

export function SignInPage(): ReactNode {
  const { sent } = signInRoute.useSearch();
  const navigate = useNavigate();
  const [email, setEmail] = useState("");
  const signIn = useMutation({
    mutationFn: () => api.signIn(email),
    onSuccess: () => navigate({ to: "/sign-in", search: { sent: email } }),
  });
  if (sent) {
    // The same words whether or not the address has an account: the mail says which.
    return (
      <CheckYourEmail
        onBack={() => void navigate({ to: "/sign-in", search: {} })}
        noMailServer={signIn.data?.no_mail_server === true}
        lead={<>We sent a link to <b className="text-ink">{sent}</b>. It works once, for 15 minutes.</>}
      />
    );
  }
  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    signIn.mutate();
  };
  return (
    <Frame title="Sign in" lead="We email you a link. No password.">
      <form onSubmit={submit} className="space-y-4">
        <Field label="Work email">
          <Input type="email" required autoComplete="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder="you@company.com" />
        </Field>
        <FormError error={signIn.error} />
        <Button type="submit" variant="primary" className="w-full" disabled={signIn.isPending}>
          Email me a link
        </Button>
      </form>
      <Providers />
      <p className="mt-5 text-center text-small text-muted">
        New to Token Controller?{" "}
        <Link to="/signup" className="font-medium text-accent hover:underline">
          Create an organization
        </Link>
      </p>
    </Frame>
  );
}

/** The link in an invite mail: the organization and the address it was sent to. */
export function InvitePage(): ReactNode {
  const { code } = inviteRoute.useParams();
  const invite = useQuery({ queryKey: ["invite", code], queryFn: () => api.invite(code), retry: false });
  const signIn = useMutation({ mutationFn: (email: string) => api.signIn(email) });
  if (invite.isPending) {
    return (
      <Frame title="Your invite">
        <Loading />
      </Frame>
    );
  }
  if (signIn.isSuccess) {
    return (
      <CheckYourEmail onBack={() => signIn.reset()} noMailServer={signIn.data.no_mail_server === true} lead={<>We sent a sign-in link to <b className="text-ink">{signIn.variables}</b>. It works once, for 15 minutes.</>} />
    );
  }
  if (invite.isError) {
    return (
      <Frame title="This invite does not work">
        <ErrorBox error={invite.error} />
        <p className="mt-4 text-small text-muted">Ask whoever invited you for a new link, or sign in if you joined already.</p>
        <Link to="/sign-in" className="mt-3 inline-block text-small font-medium text-accent hover:underline">
          Sign in
        </Link>
      </Frame>
    );
  }
  // Without a mail server nothing can be emailed, so the form would only promise a mail that never comes (onboarding round 9).
  if (invite.data.no_mail_server) {
    return (
      <Frame title={`Join ${invite.data.organization_name}`} lead={<>You were invited as <b className="text-ink">{invite.data.email}</b>.</>}>
        <Note>
          This service has no mail server (<code>TC_SMTP_URL</code>), so it cannot email you a sign-in link. Ask whoever runs it for one: they run <code>tokencontroller sign-in-link</code> with your email. See <a className="text-accent underline" href="https://docs.tokencontroller.com/self-hosting/configuration#sign-in-without-mail">Sign-in without mail</a>.
        </Note>
      </Frame>
    );
  }
  return (
    <Frame title={`Join ${invite.data.organization_name}`} lead={<>You were invited as <b className="text-ink">{invite.data.email}</b>. We email you a sign-in link; no password.</>}>
      <FormError error={signIn.error} />
      <Button variant="primary" className="w-full" disabled={signIn.isPending} onClick={() => signIn.mutate(invite.data.email)}>
        Email me a sign-in link
      </Button>
    </Frame>
  );
}

const currencies = ["USD", "EUR", "GBP", "CHF"];

/** The sign-up questions. The service applies them when the link is used. */
interface Choices {
  manages: Manages;
  reporting_currency: string;
}

/**
 * Creates an organization. With the token from the "no account" mail, the
 * address is already confirmed: the form creates the organization and signs
 * in at once. Without it, the service mails a link that does the same.
 */
export function SignUpPage(): ReactNode {
  const { token } = signUpRoute.useSearch();
  const navigate = useNavigate();
  const link = useQuery({ queryKey: ["sign-up-link", token], queryFn: () => api.signUpLink(token ?? ""), enabled: Boolean(token), retry: false, staleTime: Infinity });
  // The link can stop working while the form is open: then it is the normal form.
  const [linkGone, setLinkGone] = useState(false);
  const confirmed = token && !linkGone ? link.data?.email : undefined;
  const [form, setForm] = useState({ organization: "", email: "", name: "" });
  const [choices, setChoices] = useState<Choices>({ manages: "people", reporting_currency: "USD" });
  const [sentTo, setSentTo] = useState<string | null>(null);
  const [noMailServer, setNoMailServer] = useState(false);
  const start = `/?first_steps=${choices.manages}`;
  const signUp = useMutation({
    mutationFn: async (): Promise<"signed_in" | "sent"> => {
      const organization: NewOrganization = { organization_name: form.organization.trim(), ...(form.name.trim() ? { name: form.name.trim() } : {}), ...choices };
      if (token && confirmed) {
        await api.signUpWithLink(token, organization);
        return "signed_in";
      }
      const sent = await api.signUp(form.email.trim(), organization);
      setNoMailServer(sent.no_mail_server === true);
      return "sent";
    },
    onError: (error) => {
      if (confirmed && error instanceof ApiError && error.status === 410) {
        setLinkGone(true);
        setForm((f) => ({ ...f, email: confirmed }));
      }
    },
    onSuccess: async (result) => {
      if (result === "sent") {
        setSentTo(form.email.trim());
        return;
      }
      // Signed in now: forget the "not signed in" answer from before.
      queryClient.removeQueries({ queryKey: meQuery.queryKey });
      await navigate({ href: start, replace: true });
    },
  });
  const { SignUpNote } = additions.parts;
  if (token && link.isPending) {
    return (
      <Frame title="Create your organization">
        <Loading />
      </Frame>
    );
  }
  if (sentTo) {
    return (
      <CheckYourEmail
        onBack={() => setSentTo(null)}
        noMailServer={noMailServer}
        lead={<>We sent a link to <b className="text-ink">{sentTo}</b>. Open it to create {form.organization.trim()}. It works once, for 15 minutes.</>}
      />
    );
  }
  return (
    <Frame title="Create your organization" lead={confirmed ? <>Your email, <b className="text-ink">{confirmed}</b>, is confirmed. No card needed.</> : "No card needed."}>
      {SignUpNote ? <SignUpNote /> : null}
      {token && (link.isError || linkGone) ? (
        <Note>That link no longer works: it was used, or it is older than 15 minutes. Fill in your email and we send a new one.</Note>
      ) : null}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          signUp.mutate();
        }}
        className="space-y-4"
      >
        <Field label="Organization">
          <Input required value={form.organization} onChange={(e) => setForm((f) => ({ ...f, organization: e.target.value }))} placeholder="Kestrel Digital" />
        </Field>
        <Field label="Work email">
          {confirmed ? (
            <Input type="email" disabled value={confirmed} />
          ) : (
            <Input type="email" required autoComplete="email" value={form.email} onChange={(e) => setForm((f) => ({ ...f, email: e.target.value }))} />
          )}
        </Field>
        <Field label="Your name" hint="As your colleagues will see it. You can also add it later.">
          <Input autoComplete="name" value={form.name} onChange={(e) => setForm((f) => ({ ...f, name: e.target.value }))} />
        </Field>
        <fieldset>
          <legend className="mb-1.5 text-small font-medium text-ink-soft">Who uses the AI agents?</legend>
          <div className="grid grid-cols-2 gap-2">
            {([["people", "My team does"], ["agents", "I do, myself"]] as const).map(([value, label]) => (
              <label key={value} className={`flex cursor-pointer items-center gap-2 rounded-md border px-3 py-2 text-body ${choices.manages === value ? "border-accent bg-accent-tint" : "border-line-strong bg-surface hover:bg-hover"}`}>
                <input type="radio" name="manages" value={value} checked={choices.manages === value} onChange={() => setChoices((c) => ({ ...c, manages: value }))} className="accent-[var(--tc-ink)]" />
                {label}
              </label>
            ))}
          </div>
          <p className="mt-1.5 text-caption text-muted">This only picks your first steps; you can invite people either way. Agents include your own app&apos;s calls to an AI API, sent with a service token.</p>
        </fieldset>
        <Field label="Reporting currency" hint="The one currency your organization computes in.">
          <Select value={choices.reporting_currency} onChange={(e) => setChoices((c) => ({ ...c, reporting_currency: e.target.value }))}>
            {currencies.map((c) => (
              <option key={c}>{c}</option>
            ))}
          </Select>
        </Field>
        <FormError error={signUp.error} />
        <Button type="submit" variant="primary" className="w-full" disabled={signUp.isPending}>
          Create organization
        </Button>
      </form>
      <p className="mt-5 text-center text-small text-muted">
        Already a member?{" "}
        <Link to="/sign-in" className="font-medium text-accent hover:underline">
          Sign in
        </Link>
      </p>
    </Frame>
  );
}

export { currencies };
