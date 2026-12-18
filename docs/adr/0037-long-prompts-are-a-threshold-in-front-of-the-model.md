# Long prompts are a threshold in front of the model

Claude Haiku 5.5 costs five times as much per token when one request's prompt is over 100,000 tokens, counting cache reads and cache writes; Gemini 2.5 Pro and several OpenAI and Bedrock models do the same over 200,000 or 272,000 tokens. The price table priced every request at the short-prompt rows, so a long-document summarizer showed a fifth of its cost. LiteLLM lists these prices (`input_cost_per_token_above_100k_tokens` and the like), and the usage object of every request carries what decides the tier: its own input, cache read and cache write counts.

- **A threshold is a name in front of the model, like a tier (ADR 0035) and a region (ADR 0032).** The managed table keeps LiteLLM's long prompt prices as `above_<n>k/<name>`, in front of every tier and regional name: `above_100k/claude-haiku-5-5`, `above_100k/batch/claude-haiku-5-5`, `above_100k/us/claude-haiku-5-5`.
- **The message's own prompt decides.** The prompt is the message's input, cache read and cache write tokens. When it is over a threshold the table has rows for under one of the message's names, each kind takes the long prompt's row first, then the name's own row; over two thresholds, the higher first. Exactly at the threshold is not over it.
- **A kind without a long prompt row takes the price under it.** LiteLLM lists long prompt prices kind by kind and leaves out kinds whose price does not change. Unlike a tier, nothing is hidden: the model's own row is the provider's price for that kind.

## Why

A name in front of the model needs no change to the price row, the price file, the table screen or the API, and the lookup already ranks names by how specific they are. A field on the row would change all of them for the same result. The threshold is per request, and a message is one request; a token entry without messages stands for one request with its totals, which the docs say.

## Consequences

- About 2,200 more managed rows, found through an index by the name under the threshold, so a message's lookup stays a few index reads.
- Messages taken in before this change are priced at the long prompt rows from the next fold on, as the rows are valid from the model's first day: past Haiku 5.5 long prompts move up to their real cost.
- A token entry that sends one total for many calls can cross a threshold no single call crossed. Sending one message per call prices it right.
