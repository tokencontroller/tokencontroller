# A token kind nothing prices is refused

ADR 0024 made token kinds open names that the usage endpoints never refuse: a kind without a price row is listed and leaves the rest priced. A sender who typed `outptu` for `output` got `201`, the output went uncounted, and the only hint was the kind in `unpriced_kinds`. For a sender who writes token entries by hand that is a silent wrong cost.

- **The token entries endpoint and the CSV import refuse a kind nothing prices** with `400`, naming the kind and the kinds Token Controller reads: `input`, `output`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h`, `cache_write_30m`, `cache_write_12h` and `web_search` (`TokenKind::KNOWN`).
- **A kind the price table has a row for is taken**, from the managed table or the organization's own rows. A new kind still needs no code: add a row for it, then send it.
- **Everything else stays open.** Telemetry and provider usage objects are read by our own readers and are not checked here; a field a provider adds is left as it came. Signals of any name stay accepted.

## Why

A typo is the common case of an unknown kind from a person; a new kind from a provider arrives through a reader we update, or through a price row someone adds first. Refusing only what nothing prices keeps ADR 0024's rule that a kind with a price counts, and turns the silent case into a sentence that names the fix.

## Consequences

- The check reads the organization's log only when an entry names a kind outside the known list, so ordinary calls cost nothing more.
- A kind whose tokens are zero is not checked: it adds nothing.
- Records already in the log keep their kinds; a reread is not affected.
