# Prices

The service's built-in price table (ADR 0029, docs Reference > Price tables).

- `litellm.csv`: generated from LiteLLM's `model_prices_and_context_window.json` by `scripts/prices/update.py`. Do not edit by hand.
- `litellm-commit`: the LiteLLM commit it was read from.
- `overrides.csv`: our own rows. For its provider, model and kind, a row here replaces every LiteLLM row. Add a row here when LiteLLM lacks a model or has a price wrong.
- `LICENSE-litellm`: LiteLLM's MIT licence, which its price data comes under.

Refresh: `python3 scripts/prices/update.py`, then open a pull request with the diff.

GitHub Copilot (`github`) rows in `overrides.csv` come from GitHub's [Models and pricing for GitHub Copilot](https://docs.github.com/en/copilot/reference/copilot-billing/models-and-pricing), read on 2026-12-18 (USD per million tokens; 1 AI credit is 0.01 USD): Claude Sonnet 4 and GPT-6.3 Astra, which LiteLLM's `github_copilot` list lacks. Every other model on that page matched LiteLLM's rows on input, cached input and output.
