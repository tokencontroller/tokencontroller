# Architecture decision records

One file per decision, numbered in the order they were made. Each one says what was decided and why, in a few sentences. The docs at docs.tokencontroller.com say what the product does; these records say how it is built and why. A record never contradicts the docs. When a decision is replaced, its record is deleted in the same change that replaces it, and the new record carries the next free number; the git history keeps the old one.

| | Decision |
| --- | --- |
| 0001 | Open core: one public repo, closed features in a private one |
| 0002 | One service, one image, one database |
| 0003 | Strict Rust harness |
| 0004 | Money is an integer number of nano-units |
| 0005 | Postgres with plain SQL |
| 0006 | Cost is stored per message |
| 0009 | API-first web app |
| 0010 | Local tools share the CLI |
| 0011 | Release and deploy are split |
| 0012 | Docs on Astro Starlight |
| 0013 | How CI enforces the harness |
| 0014 | Support and newsletter in the service |
| 0017 | How `tc` reads sessions, splits them, signs in and ships |
| 0018 | Usage sources join per session and message |
| 0020 | The public repo holds the product only |
| 0022 | The organization is an append-only event log; figures are folds as of a date |
| 0023 | One filter formula over tags and attributes is the only report and access primitive |
| 0024 | The price table is the only cost basis; reported cost is a fact, never a figure |
| 0025 | Agent formats are checked against the real CLIs |
| 0026 | A shared service limits messages per organization per day |
| 0027 | Database changes come in two releases |
| 0028 | Costs connect through tags on usage and bills |
| 0029 | Prices come from LiteLLM's list, with our own rows on top |
| 0030 | Web searches are a priced kind, on a message of their own |
| 0031 | Claude Code's managed prices become rows of the contract, per attribute value |
| 0032 | Regional prices, names a cloud gives a model, and fixed fees on cloud bills |
| 0033 | Seat plan fees are spread over the work they paid for |
| 0034 | A session is submitted once the service has it, and a late one submits its window again |
| 0035 | Service tiers are a name in front of the model |
| 0036 | Telemetry names a person by a token or by a claim, and no-person messages move when an id arrives |
| 0037 | Long prompts are a threshold in front of the model |
| 0038 | A provisioned throughput month keeps what no message explains |
| 0039 | A sign-in's contract is never the fallback |
| 0040 | A seat plan's fee stays with its own messages, and Copilot calls are GitHub's |
| 0041 | A token kind nothing prices is refused |
| 0042 | Bills reach reports beside the cost |
| 0043 | A provisioned throughput fee is spread like a seat plan's |
| 0044 | OpenAI's completion windows are service tiers |
| 0045 | An API key's message falls back onto a metered contract |
| 0046 | A shared token cannot name someone who has a token of their own |
| 0047 | A bill check's side lines show only when they hold money |
| 0048 | A gateway token names whoever the gateway signed in |
| 0049 | One session splits alike in `tc` and the service, side calls and all |

The Enterprise plan features and our own billing and support tools are built in a private repo (ADR 0020). Decisions about how they plug in and how instances are run are recorded there.
