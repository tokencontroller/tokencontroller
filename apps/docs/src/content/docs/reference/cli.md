---
title: "CLI"
description: "Every tc command, flag, setting and environment variable, and the commands of the service program tokencontroller."
---

Every `tc` command. Each takes `--help` and `--json`, and `tc` works with no service connected. A message whose session file has no token counts is kept as a count error, with no cost.

## Commands {#commands}

| Command | What it does |
| --- | --- |
| `tc connect URL` | Connect to an organization with an invite link, such as `https://app.tokencontroller.com/i/kestrel-4f2a`, or to a self-hosted instance by its address. |
| `tc status` | Organization, person, agents found, rules, today's cost and share on features, when you last submitted, and an org manager's request to submit before the cutoff moves. |
| `tc review` | List your sessions since your last submit, their splits and what set them: `hand`, `rule: NAME` (such as the shipped `rule: key in branch`) or `no rule matched`. Costs under half a cent keep two significant digits, such as `$0.00017`, as in the web app. Connected, it ends with the sessions whose messages reached no contract and the web app's address to say which contract they were under; `--json` gives each session's `no_contract` count. `--all` adds the submitted ones. |
| `tc tag N NAME=VALUE…` | Set tags on session N (its number from `tc review`), such as `feature=KD-214` or `purpose=learning`. An empty value, such as `purpose=`, removes a tag. `--remember` makes the assignment a rule; it takes one tag value per name, as a rule sets one. Before the session is submitted the tags stay on this machine and go with it; on a submitted session they count at once, and the next `tc submit` submits it again. |
| `tc split N FEATURE=WEIGHT…` | Split session N between two or more features, such as `KD-231=60 KD-240=40`. Weights need not add up to 100; they become fractions that do add up to 1. `--remember` is refused: a rule names one tag value, so use `tc tag N feature=KEY --remember`. |
| `tc submit` | Submit every message of yours since your last submit, and every session that arrived or changed since, even on a day you already submitted. A session counts as submitted only once the service has it. With nothing new it tells the service there was nothing to add. For `--tag` and `--signal`, see [In CI and scripts](#scripts). |
| `tc report --by NAME\|label\|day` | Cost in a table, by any tag or attribute name, by label or by day; default `feature`. `--filter NAME=VALUE` limits it and can be repeated; `--since 2026-10-01` sets the first day (default: the first of this month). Below the table it names the models of messages not priced yet, whose cost is missing above, and the number of count errors. |
| `tc export --csv` | Every message as CSV, the only format. |
| `tc rules` | List, add, move and remove personal rules. See [Rules](#rules). |
| `tc config [KEY [VALUE]]` | Show or change a setting. Without a key it lists every setting; an empty value removes one. See [Settings](#settings). |
| `tc record` | Add what the Claude Code mod or another tool knows about a session, such as the summary and the facts, as JSON on standard input. The mod runs it for you. |
| `tc track [DIR]` | Count only sessions in tracked folders and the folders below them; this adds DIR, default the current folder. See [Folders](#folders). |
| `tc untrack DIR` | Stop tracking a folder. Once none is left, every folder counts again. |
| `tc list` | The folders sessions ran in: agents, number of sessions, last activity and whether they count. |

## Folders {#folders}

```sh
tc list                          # where your sessions ran
tc track ~/work/storefront       # count only this folder and the folders below it
tc untrack ~/work/storefront
```

With no folder tracked, `tc` counts every Claude Code and Codex session on the machine. Once one is, a session counts only when it ran in a tracked folder or below it: `~/work/shop` covers `~/work/shop/api` but not `~/work/shop-old`. A session the [Claude Code mod](/collect/claude-code) reports counts wherever it ran. The folder is the working directory the session file names.

Unsubmitted sessions that no longer count are dropped from the list on the next run, along with anything set on them by hand. Submitted messages stay as they are.

The first time a command reads sessions at a terminal while nothing is tracked, `tc` asks `Track sessions in <current folder>? [Y/n]`. Yes tracks that folder; no counts every folder and is not asked again. Scripts, CI, the GitHub Action and `--json` are never asked, and count every folder until you track one.

`tc track` and `tc untrack` print the tracked folders; with `--json`, `{"folders": [...]}`, empty when every folder counts. `tc track` exits with 1 when the folder does not exist, `tc untrack` when it was not tracked. `tc list --json` prints an array, most recent first, of `{"folder", "harnesses", "sessions", "last_at", "tracked"}`: `harnesses` holds `claude-code` and `codex`, `last_at` is a UTC time, `folder` is `null` for sessions whose files name none, and `tracked` is `true` when sessions there count.

## Rules {#rules}

```sh
tc rules                                                  # organization rules, then yours (also: tc rules list)
tc rules add branch starts-with review/ purpose=code-review
tc rules move 2 1                                         # earlier rules win
tc rules remove 1
```

A rule is a signal, a test, a value and the tag value it sets. The signals are those on the [Rules](/attribute/rules#signals) page: `branch`, `directory`, `repository`, `pull-request` (its title), `config:NAME` (a value of the repository's `.tokencontroller.toml`), `subagent` (the agent name) and `feature` (the keys found in prompts and titles). `signal:NAME` reads any other signal by its name, such as `signal:organization.id`. A captured group in a `matches` test names the feature, as in `tc rules add branch matches '(KD-\d+)' feature=$1`. The tests are `is`, `starts-with`, `contains`, `matches` (a regular expression) and `is-set`, which takes no value. Without a test, a value containing any of `^ $ * + ? ( ) [ ] { } | \` is a regular expression and any other value must match exactly.

Organization rules run before yours. Once connected, your rules live in your organization, so the web app and the mod show the same list. `tc rules` shows a rule that sets the key it finds as `feature: the key found`.

`tc --version` prints the version and, for a release build, the commit it was built from, such as `tc 1.0.0 (098ba58)`.

## Settings {#settings}

Settings are kept in `config.toml` in the `tc` folder (see `TC_HOME` below).

| Setting | What it does |
| --- | --- |
| `feature-key-pattern` | A feature key pattern, such as `^(KD\|OPS)-\d+`, for use with no service connected. Once connected, the organization's rules apply. |
| `price-table` | The path of your own price table, a CSV with the columns `provider,model,kind,price_per_million,valid_from`, as in [Price tables](/reference/pricing-tables#file). `tc` ships no prices; without this file and with no service connected, every message is not priced yet: listed with its token counts, never with a cost of zero. Once connected, the service's table is used. |
| `since` | A day, such as `2026-09-01`. Sessions that started earlier are not read. Without it, the first run reaches back 31 days. |
| `folders` | The tracked folders, set with `tc track` and `tc untrack`. `all` counts every folder without asking; an empty value removes the choice, so `tc` asks again. See [Folders](#folders). |
| `service` | The service `tc` is connected to. Set by `tc connect`. |

## In CI and scripts {#scripts}

With `--json` every command prints one JSON value and nothing else. Messages go to standard error.

| Exit code | Meaning |
| --- | --- |
| 0 | Success. |
| 1 | A mistake in the command, such as a bad argument or an unknown entry number, or a command that needs a connection while none is set up. |
| 2 | The service answered with an error or could not be reached. |
| 3 | A problem on this machine, such as a file that cannot be read or written. |

`tc submit --tag NAME=VALUE` sets a tag on every session it sends; it wins over every rule. `tc submit --signal NAME=VALUE` passes what the session files lack: `repository`, `branch`, `pull_request` or `pull_request_title`. Both can be repeated. The [GitHub Action](/collect/github-action) passes the same through the variables below.

| Variable | What it does |
| --- | --- |
| `TC_URL`, `TC_TOKEN` | The service and token to use instead of the ones `tc connect` saved. With a service token, the messages carry the token's creator as their person. |
| `TC_FEATURE`, `TC_PROJECT`, `TC_TAGS` | A feature, a project, or tags such as `purpose=code-review` for every session in this run. |
| `TC_SIGNALS` | Signals for every session in this run, as JSON, such as `{"repository":"kestrel/storefront","pull_request":12}`. The names are those of `--signal`. |
| `TC_HOME` | The folder for `config.toml` and the local event log `tc.sqlite`, which `tc` folds with the same accounting core as the service. Default: `tokencontroller` in the system's folder for application data (`$XDG_DATA_HOME` or `~/.local/share` on Linux, `~/Library/Application Support` on macOS, `%APPDATA%` on Windows). |
| `CLAUDE_CONFIG_DIR`, `CODEX_HOME` | Where Claude Code and Codex keep their session files, as the agents themselves read them. |

## The service program {#server}

The service's own program is `tokencontroller`. In the open image it takes these commands; run them in the container, such as `docker compose exec tokencontroller tokencontroller reread …`. `serve`, `sign-in-link`, `reread` and `run-job` read the service's [environment variables](/self-hosting/configuration#vars), `seed` needs only `DATABASE_URL`, and `openapi` and `otlp-decode` need none.

| Command | What it does |
| --- | --- |
| `tokencontroller serve` | Runs the service. The default when no command is given. |
| `tokencontroller seed` | Loads the example organization of the [worked month](/concepts#month). Safe to run more than once. |
| `tokencontroller openapi` | Prints the OpenAPI document of the [HTTP API](/reference/api). |
| `tokencontroller sign-in-link EMAIL` | Prints a sign-in link for a member, or for an address that signed up in the last day a link that creates its organization: for an instance whose mail does not work. See [Sign-in without mail](/self-hosting/configuration#sign-in-without-mail). |
| `tokencontroller otlp-decode logs\|traces\|metrics [--content-type TYPE] [--content-encoding ENCODING] FILE` | Reads one saved OpenTelemetry export request the way the [OpenTelemetry endpoint](/collect/telemetry) does and prints, as JSON, the messages and activities it holds, after content text is removed. `-` reads standard input; without `--content-type` the body is protobuf. |
| `tokencontroller run-job NAME` | Runs one background job now and waits for it, such as `exchange-rates` after a [company certificate authority](/self-hosting/configuration#company-ca) was set, and prints whether it succeeded or its error. The names are those on the status endpoint. When the service is running the job at that moment, it says so and leaves it alone. |
| `tokencontroller reread ORGANIZATION_ID` | Reads an organization's stored OpenTelemetry records again with this version, oldest first, and adds the model calls and activities not on record yet. Each re-read is logged with the version. Token entries and CSV files are read whole on arrival, so they are not read again. What a re-read adds does not count against a daily cap. |

The Enterprise image takes `serve`, `seed` and `openapi`.
