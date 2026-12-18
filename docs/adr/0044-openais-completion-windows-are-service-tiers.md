# OpenAI's completion windows are service tiers

OpenAI's background requests can ask for a completion window (`background_options.completion_window`): `soonest`, `2h` or `8h`. On GPT-6.3 Astra, GPT-6.2 Astra, GPT-6.2 Sol, GPT-6.1 Terra and GPT-6 Luna the 2-hour window is 30 percent below Standard and the 8-hour window 40 percent below (developers.openai.com/api/docs/pricing, /api/docs/guides/background), and these models launch without Flex processing, so the windows are how OpenAI wants long jobs run. Token Controller priced them at Standard, so an overnight job showed up to two thirds more than it cost, and `service_tier: "8h"` was not priced yet.

- **A discounted window is a tier, a name in front of the model (ADR 0035).** The managed table gets `2h/<model>` and `8h/<model>` rows for the models OpenAI names, every token price times 0.7 and 0.6, with the regional and long-prompt names as for every tier (`above_272k/8h/us/gpt-6.2-sol`). LiteLLM lists no price for them, so `scripts/prices/update.py` works them out from the Standard rows, as it does for Anthropic's batch half.
- **A message says its window with the signal `completion_window`.** The response does not name it, so the sender copies it from the request. On a standard tier, or with none, a `2h` or `8h` window is the message's tier; another tier the sender names wins. `soonest` is a standard tier, and `service_tier: "8h"` reads the same as the window.
- **"Not priced yet" names the tier.** A message of a tier with no row is listed as `openai/gpt-6.2-sol (service tier flex)`, not only as the model, whose standard rows are there.

## Also: LiteLLM's route in front of a model

A LiteLLM proxy reports `bedrock/us.anthropic.claude-sonnet-5` or `vertex_ai/claude-sonnet-5`, which no row is named. The route prefix is LiteLLM's own name for the provider it called (the same map `scripts/prices/update.py` uses for its rows), so it is the sender's word for who served the call, not a guess from the model's name (ADR 0028). For a token entry with `usage_format: "litellm"`, a model with a known route in front is the model behind it under the route's provider (`bedrock/converse/` and `bedrock/invoke/` too); a provider the sender reports wins, and another provider's route then stays part of the name. Only LiteLLM's usage object says its names carry LiteLLM's routes: OpenRouter's `anthropic/claude-sonnet-5` is a model of its own, priced at the rows an organization adds for OpenRouter's names, never at Anthropic's list price. A model name without a route still never names a provider.

## Why

The windows discount every token rate of a call, which is what a tier row already expresses; a multiplier on the message would be a second way to price a tier. Working the rows out in the price script keeps them in the file the table screen shows and lets an organization override them like any other row.

## Consequences

- 390 more managed rows. Prices for a model OpenAI later adds to the windows need its name in `WINDOW_MODELS` in the script.
- Figures are folds of the log, and the window rows are valid from the first day of the table: a message already on record with a `completion_window` signal, or `service_tier` `2h` or `8h`, is priced at its window from the next fold, in reports of any date. Only figures exported before this change still show Standard.
