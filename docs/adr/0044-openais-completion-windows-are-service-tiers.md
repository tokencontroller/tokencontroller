# OpenAI's completion windows are service tiers

OpenAI's background requests can ask for a completion window (`background_options.completion_window`): `soonest`, `2h` or `8h`. On GPT-6.3 Astra, GPT-6.2 Astra, GPT-6.2 Sol, GPT-6.1 Terra and GPT-6 Luna the 2-hour window is 30 percent below Standard and the 8-hour window 40 percent below (developers.openai.com/api/docs/pricing, /api/docs/guides/background), and these models launch without Flex processing, so the windows are how OpenAI wants long jobs run. Token Controller priced them at Standard, so an overnight job showed up to two thirds more than it cost, and `service_tier: "8h"` was not priced yet.

- **A discounted window is a tier, a name in front of the model (ADR 0035).** The managed table gets `2h/<model>` and `8h/<model>` rows for the models OpenAI names, every token price times 0.7 and 0.6, with the regional and long-prompt names as for every tier (`above_272k/8h/us/gpt-6.2-sol`). LiteLLM lists no price for them, so `scripts/prices/update.py` works them out from the Standard rows, as it does for Anthropic's batch half.
- **A message says its window with the signal `completion_window`.** The response does not name it, so the sender copies it from the request. On a standard tier, or with none, a `2h` or `8h` window is the message's tier; another tier the sender names wins. `soonest` is a standard tier, and `service_tier: "8h"` reads the same as the window.
- **"Not priced yet" names the tier.** A message of a tier with no row is listed as `openai/gpt-6.2-sol (service tier flex)`, not only as the model, whose standard rows are there.

## Why

The windows discount every token rate of a call, which is what a tier row already expresses; a multiplier on the message would be a second way to price a tier. Working the rows out in the price script keeps them in the file the table screen shows and lets an organization override them like any other row.

## Consequences

- 390 more managed rows. Prices for a model OpenAI later adds to the windows need its name in `WINDOW_MODELS` in the script.
- Messages already on record keep their figures; a window sent before this change was priced at Standard.
