---
title: "People"
description: "Invite people one by one or import them from a CSV file with their teams and other ids, and what the invite email asks them to do."
---

When more people use agents than you want to invite one by one, you may bring them in from a file you already have, such as an export of your directory. _People_ in the web app lists everyone in the organization with their attributes and the ids their agents report. An org manager invites one person there, or imports many at once. With many people, each list shows 25 at a time, and the search above the list looks through everyone by name, email, attribute or other id.

## Invite a person {#invite}

_Invite a person_ takes an email and a name. The person gets a [role](/account/roles), agent manager unless you change it: they send their own agents' usage and see what it costs, nothing more. The email names the role, says what it lets them do, and has a link that signs them in. The People list shows each role with what it allows.

_How they send usage_ decides what the email asks of them. Pick **telemetry from managed settings** when you roll out [telemetry](/collect/telemetry) for everyone: the email says there is nothing to install, their usage arrives once your settings reach their machine, and the link lets them see it. It asks them to tell you if their sessions don't show up, since Token Controller cannot tell whether one machine has the settings. Pick **they install tc and the Claude Code mod** and the email says how to connect their agents:

| Step | What the email says |
| --- | --- |
| 1 | Install the CLI with Homebrew, or download it on Windows. |
| 2 | `tc connect` with the invite link, which signs the CLI in. |
| 3 | In Claude Code, add the mod with `/plugin marketplace add` and `/plugin install`. |

The choice starts at telemetry once you have an organization token or telemetry has arrived, and at the install steps before that, so you may pick telemetry even when you invite before your settings go out. An invite that was not used yet can be sent again from the list, with the same steps. A self-hosted service without a [mail server](/self-hosting/configuration#sign-in-without-mail) sends no email: the web app says so and shows the person's invite link to pass on yourself. That link opens their invite page and does not sign them in: signing in needs a mail server, or a link printed with `tokencontroller sign-in-link` ([sign-in without mail](/self-hosting/configuration#sign-in-without-mail)).

## Import from a CSV file {#import}

```csv
email,name,team,role,other_ids
mei@fernhill.example,Mei Lin,data,,mei-gh
arjun@fernhill.example,Arjun Rao,web,org manager,arjun-gh;arjun@home.example
```

_Import people_ reads the file and shows what it would do before anything is written: who is invited and with which role, who changes, each row's attributes and other ids, which attribute values are new, and how many messages waiting on [no person](#no-person) move to each person. Messages that name someone in the file but stay on no person are counted apart, with the reason: a [claim through the shared token](#no-person) on someone with a token of their own, or a message dated before the [cutoff](/account/cutoff) when you cannot adjust. Without invites the preview counts the new people as added, not invited. The header row names the columns:

| Column | Needed | Holds |
| --- | --- | --- |
| `email` | Yes | The address the person signs in with. |
| `name` | No | Their name. |
| `role` | No | `agent manager` (the default) or `org manager`, for new people. A people manager needs filters, so make them one under _Grants and roles_ after the import. Members already on record keep their role. |
| `other_ids` | No | [Other ids](#other-ids), separated by spaces or semicolons. They are added to the ones a member already has. |
| An attribute name, such as `team`, `department` or `location` | No | Its value for the person, such as `web`. A value that is not on record yet is added, so a file can bring the teams with the people. |

A new address is invited; an address already in the organization gets the row's name, attributes and other ids. A changed attribute holds from the day of the import, so earlier messages keep the old team. Commas or semicolons both work as the separator. One file takes up to 1,000 people.

A user export from your directory works as it comes. Google Workspace's user download is read by its own columns (`Email Address [Required]`, `First Name [Required]` and `Last Name [Required]`), Microsoft Entra's by `mail` (or `userPrincipalName` where `mail` is empty) and `displayName`, and `Primary email`, `Display name` or `Given name` and `Surname` from other directories too. Columns of such an export that are no attribute name of the organization, such as `Password` or `Org Unit Path`, are left out and named in the preview. To bring one in, read it as an attribute in the preview, such as `Org Unit Path` as `team`: a path such as `/Engineering/Data` is read as its last part, `Data`. You can also add its name under _Attributes_ first. A value that differs from one on record only in case is read as the one on record, so `Data` is the `data` you have. Accounts the export marks as suspended or archived (Workspace) or not enabled (Entra) are left out too. In a file you write yourself, a column that is no attribute name is refused, so a misspelt `team` is caught.

Nothing is written while a row has an error, such as an address outside your sign-in domains or an other id that already names someone else; the preview names the line. The import button counts the invites it sends, such as _Import and send 200 invites_. You can choose not to email the invites, for example when you tell people yourself. People then marks them _not invited yet_, and _Invite all not yet invited_ sends all their invites at once when you are ready, with the steps you pick. Importing the same file again says how many in it were never sent an invite, and sends theirs too when you leave the invites on. A file that would pass your plan's member limit is refused; see [Plans and limits](/plans#members).

The same import is `POST /members/import` in the [API](/reference/api/organization#import).

## Other ids {#other-ids}

An agent may report a person by another address or id than the one they sign in with, such as a personal claude.ai login, an account id or a GitHub login. Add those under _Other ids_ on the person's row, so their [telemetry](/collect/telemetry#person) is theirs. A member's own email always names them, and one id names one member.

## Spend on no person {#no-person}

Telemetry whose agent names no member waits on _no person_, for example during a rollout before everyone's address is known. An org manager sees it under _Spend on no person_, with a line at the top of _People_ and on the _Overview_ that leads there: its cost, and each id it carried, such as `user.email` or Copilot's `user.name`, with the machines it came from. A message that carried several ids counts once, under the first, and the others are shown beside it; giving a member any of them claims it. Type the member's name or email under _Whose is it?_ and choose _This is_: the messages that carry the id move to them at once, and the id joins their other ids when no one else has it. The message that follows says how many moved. Inviting or importing someone whose address waited there moves their messages too. Messages whose model the price table cannot price yet show _not priced yet_, as on Bills and Reports. See [who a message belongs to](/collect/telemetry#person).

An id that names a member who has an [organization token of their own](/collect/telemetry#claims), sent with the shared token, is marked _claimed through the shared token_ and stays here: their own token is the proof, and the shared token cannot name them. Someone may have deleted their token file and claimed a colleague, or the member's token has not reached that machine yet. The machines column says where it came from. When you know the messages are theirs, such as usage from before their token reached them, choose _This is_ on the row: your choice moves them, which the shared token cannot. Later messages sent the same way stay here again until you say so. If that member signs in to Claude Code through a Claude apps gateway, relay the gateway with a [gateway token](/collect/telemetry#gateway-token): its sign-in names them, token or not. An id a Claude apps gateway relayed with a gateway token that its sign-in did not set, such as an `enduser.id`, is marked _claimed through the gateway token, not its sign-in_, and stays here the same way. An id you saved on such a member yourself, under _Other ids_, marks its waiting messages the same way. The line on the _Overview_ counts these claims apart from messages that named no member, by the same rule the import preview counts them with. Revoking a member's own token moves what waited here for them at once.

Some agents send no id at all: Codex or Gemini CLI on an API key, or Copilot CLI with `telemetry.capture.identity` off. Their messages are listed as _Messages with no id_, by agent and by machine where the agent names one. No id can claim them, so they stay on no person. To name the person from then on, give that machine an [organization token for one person](/collect/telemetry#claims), or set the person's email for the agent.

## Ids that named someone {#claims}

The ids an agent sends are not checked: anyone with the organization token can send a colleague's address. _Ids that named someone_ lists, per member, the ids by which telemetry named them and the machines they came from. An id sent from more than one machine is marked _several machines_: one person on two laptops is fine, but a laptop that claims a colleague stands out. Telemetry sent with an [organization token for one person](/collect/telemetry#claims) is theirs by the token, and is not listed. Ids a Claude apps gateway relayed with a [gateway token](/collect/telemetry#gateway-token) are listed as _gateway sign-in_: the gateway signed that person in.

When telemetry sent with a token for one person carries another member's id, such as Anna's token with `user.email` set to Markus's address, the messages stay on Anna: the token decides. _Tokens for one person that named someone else_ lists each such id with the token's person, the member the id names, the messages and the machines, so a token or settings file copied to someone else's machine stands out. Each message's `signals.resource.person_by` says how it found its person ([Messages](/reference/api/messages#person-by)).
