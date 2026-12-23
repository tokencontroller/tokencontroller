---
title: "CSV import"
description: "Bring in usage no agent or tool reports, from a CSV file, through the CSV import endpoint."
---

You may have usage that no agent or tool reports, such as an export from another tool or figures someone kept in a spreadsheet. You can bring it in as a CSV file, one message or one session per row. The rows become source records like any other, dated when the work happened, and the messages are yours.

## CSV import {#csv}

```csv
agent_harness,provider,model,started_at,ended_at,tokens.input,tokens.output,tokens.cache_read,summary,feature,tags.purpose
claude-code,anthropic,claude-sonnet-5,2026-09-18T09:12:00Z,2026-09-18T09:40:00Z,41200,6100,18200,Fixed the cart total,KD-214,product
```

The columns are the fields of the [token entry schema](/reference/token-entry), with a dot for nested fields: `tokens.input`, `tokens.cache_write_1h` or any other `tokens.<kind>`, `signals.branch` or any other `signals.<name>`, and one `tags.<name>` column per tag, such as `tags.purpose`. `agent_harness`, `model`, `started_at` and `ended_at` are required. A token kind left out of a row has no tokens; a row with no counts at all is a count error and has no cost. Commas or semicolons both work, and up to 10,000 rows fit in one file.

`tc export --csv` writes the same format, one row per message, and the import takes its file as it is. A `message_id` column makes each row one message of the session in `session_id`, so sending the file again counts nothing twice. When `tc` split a message, it writes a row per part with its `fraction`; the parts of one message, adding up to 1, come in as one message split that way. The columns `tc` adds for you to read, `cost`, `currency`, `label`, `status` and `assigned_by`, are read past: the service prices each message itself.

In the web app, choose _Import CSV_ on _Check and submit_ and drop the file; _Download a template_ gives the columns with one example row. It shows how many rows it can read and the problem in each row it could not read, and saves nothing until you choose _Import_. The imported sessions are yours, under _Check and submit_. If any row cannot be read, nothing is saved.

Through the API, send the file signed in as yourself, first to `POST /api/v1/token-entries/csv/preview`, which answers the same, then to `POST /api/v1/token-entries/csv`. The calls are on the [API page](/reference/api/messages#csv).

The file is stored as it arrived, as a received record, like everything a usage endpoint takes in; see [What the usage endpoints keep](/collect#received).

## One message at a time {#manual}

For a single message, send it as a [token entry](/collect/token-entries).
