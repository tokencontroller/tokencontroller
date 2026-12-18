#!/usr/bin/env python3
"""Refreshes prices/litellm.csv from LiteLLM's price list (ADR 0029).

    python3 scripts/prices/update.py            # LiteLLM's main as of now
    python3 scripts/prices/update.py <commit>   # a given LiteLLM commit
    python3 scripts/prices/update.py --file model_prices.json --commit <sha>

Reads model_prices_and_context_window.json from github.com/BerriAI/litellm
at one commit, keeps the text models of the providers in PROVIDERS, and
writes their prices per million tokens into prices/litellm.csv. Rows are
records: a price seen before keeps its row, a changed price gets a new row
valid from today (UTC), and a model LiteLLM drops keeps its rows. The commit
read goes into prices/litellm-commit. prices/overrides.csv is ours and is
never touched here; its rows win over these (apps/server price_table).

Regional prices keep the region in front of the model name, as the price
table looks them up for a message that says where it ran: LiteLLM's Azure
data zone entries (`azure/eu/gpt-5.1` becomes `eu/gpt-5.1`), its Bedrock
in-region entries (`bedrock/eu-central-1/...` becomes `eu-central-1/...`),
and rows worked out from LiteLLM's regional multipliers: `regional/<model>`
for a Vertex model whose regional endpoints cost more than the global one,
`eu/<model>` and `us/<model>` for an OpenAI model with data residency.

Long prompt prices keep the threshold in front of every other name (ADR
0037): LiteLLM's `input_cost_per_token_above_100k_tokens` becomes the row
`above_100k/<model>` (and `above_100k/batch/<model>`, `above_100k/us/<model>`
for its tiers and regions), which the price table uses for a call whose
prompt (input, cache reads and cache writes) is over 100,000 tokens.

Standard library only. Prints what changed.
"""

from __future__ import annotations

import csv
import datetime
import decimal
import json
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
CSV_PATH = ROOT / "prices" / "litellm.csv"
COMMIT_PATH = ROOT / "prices" / "litellm-commit"
REPO = "https://github.com/BerriAI/litellm"
RAW = "https://raw.githubusercontent.com/BerriAI/litellm/{commit}/model_prices_and_context_window.json"

# LiteLLM's provider key -> ours. Explicit on purpose: the provider is never
# guessed (ADR 0028). A LiteLLM provider not listed here is left out.
PROVIDERS = {
    "anthropic": "anthropic",
    "openai": "openai",
    "gemini": "google",
    "vertex_ai": "gcp_vertex",
    "vertex_ai-anthropic_models": "gcp_vertex",
    "vertex_ai-language-models": "gcp_vertex",
    "vertex_ai-mistral_models": "gcp_vertex",
    "bedrock": "aws_bedrock",
    "bedrock_converse": "aws_bedrock",
    "azure": "azure_foundry",
    "azure_ai": "azure_foundry",
    "github_copilot": "github",
}

# The prefix LiteLLM puts in front of some model names, by its provider key.
PREFIXES = ("vertex_ai/", "gemini/", "azure/", "azure_ai/", "bedrock/", "github_copilot/", "anthropic/", "openai/")

# The regions LiteLLM writes between the prefix and the model name that we
# keep, by our provider: Azure's data zones, and AWS regions. Anything else
# there (a publisher, a commitment term, a route) is left out as before.
AZURE_ZONES = {"eu", "us"}
AWS_REGION = re.compile(r"^[a-z]{2}(-gov)?-[a-z]+-[0-9]+$")

# LiteLLM's multipliers for regional prices: the field, and the region name
# the rows get in front of the model. Vertex charges one price for every
# regional or multi-region endpoint and less for the global one; OpenAI
# charges more for data residency in the EU and the US.
REGIONAL_MULTIPLIERS = {
    "gcp_vertex": (("regional_endpoint_uplift_multiplier", "regional"),),
    "openai": (
        ("regional_processing_uplift_multiplier_eu", "eu"),
        ("regional_processing_uplift_multiplier_us", "us"),
    ),
}

# LiteLLM's field -> our token kind (ADR 0028: kinds are open names).
KINDS = {
    "input": "input_cost_per_token",
    "output": "output_cost_per_token",
    "cache_read": "cache_read_input_token_cost",
    "cache_write": "cache_creation_input_token_cost",
    "cache_write_1h": "cache_creation_input_token_cost_above_1hr",
    "cache_write_12h": "cache_creation_input_token_cost_above_12hr",
}

# A model with a 12-hour cache write price (OpenAI) keeps its cache for 30
# minutes by default: its plain cache write price is the 30-minute one, and
# OpenAI's usage object tells the two apart (ADR 0035).
HALF_HOUR_WRITE = ("cache_write_30m", "cache_write", "cache_write_12h")

# LiteLLM's suffix for a service tier's prices -> the tier name the rows get
# in front of the model (ADR 0035). OpenAI renamed Priority processing to
# Fast mode; its API answers "priority" for it, which the price table reads
# as "fast".
TIERS = {
    "_batches": "batch",
    "_flex": "flex",
    "_priority": "fast",
    "_ultrafast": "ultrafast",
}

# Tier prices LiteLLM lists as a multiplier of the standard ones, in
# `provider_specific_entry`, by our provider: Anthropic's fast mode.
TIER_MULTIPLIERS = {"anthropic": (("fast", "fast"),)}

# Where a provider documents a tier as one multiplier of every token price,
# a kind LiteLLM lists no tier price for is worked out from it: Anthropic's
# Batch API is 50 percent of every price, cache writes and reads included.
TIER_DISCOUNTS = {("anthropic", "batch"): "0.5"}

# OpenAI's discounted background completion windows
# (`background_options.completion_window`), each a share of the Standard
# token prices on the models OpenAI names: "30% below Standard for the
# 2-hour completion window and 40% below Standard for the 8-hour"
# (developers.openai.com/api/docs/pricing and /api/docs/guides/background).
# LiteLLM lists no price for them, so the rows are worked out, with the
# window as the tier in front of the model (`8h/gpt-6.2-sol`).
WINDOW_DISCOUNTS = {"openai": (("2h", "0.7"), ("8h", "0.6"))}
WINDOW_MODELS = {
    "openai": {"gpt-6.3-astra", "gpt-6.2-astra", "gpt-6.2-sol", "gpt-6.1-terra", "gpt-6-luna"},
}

# Regional prices LiteLLM lists as a multiplier in `provider_specific_entry`,
# by our provider: Anthropic's US-only inference (`inference_geo: "us"`).
REGIONAL_ENTRY_MULTIPLIERS = {"anthropic": (("us", "us"),)}

# LiteLLM's price of one web search, by search context size. Providers that
# charge per search (Anthropic: 10 US dollars per 1,000) charge one price for
# every size; the medium size is the default where they differ. A search is
# counted as one unit of the kind `web_search` (ADR 0030), so its price per
# million is a million searches.
SEARCH_FIELD = "search_context_cost_per_query"
SEARCH_SIZE = "search_context_size_medium"

MODES = {"chat", "responses", "completion"}

# The first day of a row for a model seen for the first time: prices stand
# from the start until a newer row (the old hand-kept table started here).
FIRST_DAY = "2025-01-01"

HEADER = ["provider", "model", "kind", "price_per_million", "valid_from"]


def per_million(cost: object) -> str | None:
    """A cost per token as a price per million, at most 9 decimals."""
    if isinstance(cost, bool) or not isinstance(cost, (int, float, str)):
        return None
    try:
        value = decimal.Decimal(str(cost)) * 1_000_000
    except decimal.InvalidOperation:
        return None
    if value <= 0:
        return None
    value = value.quantize(decimal.Decimal("0.000000001"), rounding=decimal.ROUND_HALF_UP).normalize()
    text = format(value, "f")
    return text


def model_name(key: str, provider: str = "") -> str | None:
    """The model as a harness reports it, or None for names no harness sends.

    A regional entry keeps its region in front: `eu/gpt-5.1` for Azure's EU
    data zone, `eu-central-1/anthropic.claude-v2:1` for a Bedrock region.
    """
    for prefix in PREFIXES:
        if key.startswith(prefix):
            key = key[len(prefix):]
            break
    if key.startswith("ft:") or not key:
        return None
    if "/" in key:
        region, _, rest = key.partition("/")
        kept = (provider == "azure_foundry" and region in AZURE_ZONES) or (
            provider == "aws_bedrock" and AWS_REGION.match(region) is not None
        )
        if not kept or not rest or "/" in rest or rest.startswith("ft:"):
            return None
    return key


def times(price: str, multiplier: object) -> str | None:
    """A price per million times a multiplier, at most 9 decimals."""
    if isinstance(multiplier, bool) or not isinstance(multiplier, (int, float, str)):
        return None
    try:
        factor = decimal.Decimal(str(multiplier))
    except decimal.InvalidOperation:
        return None
    if factor <= 0:
        return None
    value = (decimal.Decimal(price) * factor).quantize(decimal.Decimal("0.000000001"), rounding=decimal.ROUND_HALF_UP).normalize()
    return format(value, "f")


def regional(provider: str, model: str, entry: dict, rows: dict[str, str]) -> list[tuple[str, dict[str, str]]]:
    """The regional names and token prices LiteLLM's multipliers give a model."""
    found = []
    specific = entry.get("provider_specific_entry")
    specific = specific if isinstance(specific, dict) else {}
    multipliers = [(entry.get(field), region) for field, region in REGIONAL_MULTIPLIERS.get(provider, ())]
    multipliers += [(specific.get(field), region) for field, region in REGIONAL_ENTRY_MULTIPLIERS.get(provider, ())]
    for multiplier, region in multipliers:
        if multiplier is None or "/" in model:
            continue
        scaled = {kind: times(price, multiplier) for kind, price in rows.items()}
        if all(price is not None for price in scaled.values()):
            found.append((f"{region}/{model}", {kind: price for kind, price in scaled.items() if price is not None}))
    return found


# LiteLLM's fields for prices of prompts over a number of tokens, such as
# `input_cost_per_token_above_200k_tokens`; a tier's suffix may follow.
ABOVE = re.compile(r"_above_([0-9]+)k_tokens")


def token_prices(entry: dict, suffix: str = "") -> dict[str, str]:
    """A LiteLLM entry's token prices by our kind, for one tier's suffix."""
    rows = {}
    for kind, field in KINDS.items():
        price = per_million(entry.get(field + suffix))
        if price is not None:
            rows[kind] = price
    half_hour, plain, half_day = HALF_HOUR_WRITE
    if half_day in rows and plain in rows:
        rows[half_hour] = rows[plain]
    return rows


def tiered(provider: str, model: str, entry: dict, rows: dict[str, str], above: str = "") -> list[tuple[str, dict[str, str]]]:
    """The tier names and token prices of a model: `batch/<model>` and the
    like, from LiteLLM's tier prices or its tier multipliers, each with its
    regional names in front of the model. With `above` (such as
    `_above_200k_tokens`), the tier prices of a long prompt."""
    if "/" in model:
        return []
    tiers: list[tuple[str, dict[str, str]]] = []
    for suffix, tier in TIERS.items():
        own = token_prices(entry, above + suffix)
        if "input" not in own or "output" not in own:
            continue
        discount = TIER_DISCOUNTS.get((provider, tier))
        if discount is not None:
            for kind, price in rows.items():
                if kind not in own:
                    scaled = times(price, discount)
                    if scaled is not None:
                        own[kind] = scaled
        tiers.append((tier, own))
    specific = entry.get("provider_specific_entry")
    specific = specific if isinstance(specific, dict) else {}
    for field, tier in TIER_MULTIPLIERS.get(provider, ()):
        if field not in specific or any(name == tier for name, _ in tiers):
            continue
        scaled = {kind: times(price, specific[field]) for kind, price in rows.items()}
        if all(price is not None for price in scaled.values()):
            tiers.append((tier, {kind: price for kind, price in scaled.items() if price is not None}))
    if model in WINDOW_MODELS.get(provider, ()):
        for tier, share in WINDOW_DISCOUNTS.get(provider, ()):
            # The discount is on token rates: a web search fee is copied
            # unchanged, as for every tier.
            scaled = {kind: times(price, share) for kind, price in rows.items() if kind != "web_search"}
            tiers.append((tier, {kind: price for kind, price in scaled.items() if price is not None}))
    found = []
    for tier, own in tiers:
        found.append((f"{tier}/{model}", own))
        found.extend((f"{tier}/{name}", scaled) for name, scaled in regional(provider, model, entry, own))
    return found


def long_prompts(provider: str, model: str, entry: dict) -> list[tuple[str, dict[str, str]]]:
    """The names and token prices of a model's long prompts: for each
    threshold LiteLLM lists, `above_<n>k/<name>` for the model and each of
    its tier and regional names. A kind with no price of its own over the
    threshold is left out: the price table then takes the price under it."""
    found = []
    thresholds = sorted({int(match.group(1)) for key in entry for match in [ABOVE.search(key)] if match})
    for threshold in thresholds:
        above = f"_above_{threshold}k_tokens"
        own = token_prices(entry, above)
        if not own:
            continue
        # A provider that lists no cache write price charges cache writes as
        # input, also over the threshold.
        if KINDS["cache_write"] not in entry and "input" in own:
            own.setdefault("cache_write", own["input"])
        names = [(model, own), *regional(provider, model, entry, own), *tiered(provider, model, entry, own, above)]
        found.extend((f"above_{threshold}k/{name}", prices) for name, prices in names)
    return found


def convert(listing: dict) -> tuple[dict[tuple[str, str, str], str], list[str]]:
    """LiteLLM's list as {(provider, model, kind): price}, and the conflicts."""
    prices: dict[tuple[str, str, str], str] = {}
    seen: dict[tuple[str, str], str] = {}
    dropped: set[tuple[str, str]] = set()
    conflicts = []
    # Search prices are compared apart: an entry that lists none says
    # nothing, so it does not drop the model's token prices.
    searches: dict[tuple[str, str], set[str]] = {}
    for key in sorted(listing):
        entry = listing[key]
        if not isinstance(entry, dict) or entry.get("mode") not in MODES:
            continue
        provider = PROVIDERS.get(entry.get("litellm_provider"))
        if provider is None:
            continue
        model = model_name(key, provider)
        if model is None:
            continue
        rows = token_prices(entry)
        if "input" not in rows or "output" not in rows:
            continue
        # A provider that lists no cache write price charges cache writes as
        # input: the tokens are billed as plain input.
        rows.setdefault("cache_write", rows["input"])
        derived = [*regional(provider, model, entry, rows), *tiered(provider, model, entry, rows)]
        search = entry.get(SEARCH_FIELD)
        if isinstance(search, dict):
            price = per_million(search.get(SEARCH_SIZE))
            if price is not None:
                # A web search costs the same in every region and tier: it
                # is a fee per search, not a token price.
                for named in [model, *(name for name, _ in derived)]:
                    searches.setdefault((provider, named), set()).add(price)
        for named, named_rows in [(model, rows), *derived, *long_prompts(provider, model, entry)]:
            name = (provider, named)
            if name in dropped:
                continue
            if name in seen:
                before = {k: v for (p, m, k), v in prices.items() if (p, m) == name}
                if before != named_rows:
                    conflicts.append(f"{provider}/{named}: {seen[name]} and {key} differ; left out")
                    for kind in before:
                        del prices[(provider, named, kind)]
                    dropped.add(name)
                continue
            seen[name] = key
            for kind, price in named_rows.items():
                prices[(provider, named, kind)] = price
    for (provider, model), found in sorted(searches.items()):
        if (provider, model) not in seen or (provider, model) in dropped:
            continue
        if len(found) == 1:
            prices[(provider, model, "web_search")] = next(iter(found))
        else:
            conflicts.append(f"{provider}/{model}: web search prices {sorted(found)} differ; left out")
    return prices, conflicts


def read_rows() -> list[dict[str, str]]:
    if not CSV_PATH.exists():
        return []
    with CSV_PATH.open(newline="") as handle:
        return list(csv.DictReader(handle))


def merge(rows: list[dict[str, str]], prices: dict[tuple[str, str, str], str], today: str) -> tuple[list[dict[str, str]], list[str]]:
    latest: dict[tuple[str, str, str], dict[str, str]] = {}
    for row in rows:
        key = (row["provider"], row["model"], row["kind"])
        if key not in latest or row["valid_from"] >= latest[key]["valid_from"]:
            latest[key] = row
    changes = []
    out = list(rows)
    for key, price in sorted(prices.items()):
        before = latest.get(key)
        if before is None:
            out.append(dict(zip(HEADER, (*key, price, FIRST_DAY))))
            changes.append(f"new {'/'.join(key)} {price}")
        elif decimal.Decimal(before["price_per_million"]) != decimal.Decimal(price):
            if before["valid_from"] == today:
                before["price_per_million"] = price
            else:
                out.append(dict(zip(HEADER, (*key, price, today))))
            changes.append(f"changed {'/'.join(key)} {before['price_per_million']} -> {price} from {today}")
    out.sort(key=lambda r: (r["provider"], r["model"], r["kind"], r["valid_from"]))
    return out, changes


def main(argv: list[str]) -> int:
    commit = None
    path = None
    args = list(argv)
    while args:
        arg = args.pop(0)
        if arg == "--file":
            path = args.pop(0)
        elif arg == "--commit":
            commit = args.pop(0)
        else:
            commit = arg
    if commit is None:
        out = subprocess.run(["git", "ls-remote", REPO, "refs/heads/main"], capture_output=True, text=True, check=True)
        commit = out.stdout.split()[0]
    if path:
        listing = json.loads(pathlib.Path(path).read_text())
    else:
        with urllib.request.urlopen(RAW.format(commit=commit), timeout=60) as response:
            listing = json.load(response)
    prices, conflicts = convert(listing)
    today = datetime.datetime.now(datetime.UTC).date().isoformat()
    rows, changes = merge(read_rows(), prices, today)
    with CSV_PATH.open("w", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=HEADER, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    COMMIT_PATH.write_text(commit + "\n")
    for line in conflicts:
        print("conflict:", line)
    for line in changes:
        print(line)
    print(f"{len(rows)} rows from LiteLLM {commit[:12]}, {len(changes)} changed")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
