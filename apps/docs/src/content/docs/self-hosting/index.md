---
title: "Run it yourself"
description: "Run Token Controller on your own servers: one Docker image, one Postgres database, upgrades and backups."
---

Self-hosted Token Controller is the same product as the hosted Team plan, from the same open code, with every Team plan feature. The hosted service adds only our billing, support and feedback.

## What you run {#stack}

| Part | What it is |
| --- | --- |
| The service | One program, written in Rust, in one Docker image. It serves the HTTP API and the web app, receives telemetry over OpenTelemetry (HTTP, as protobuf or JSON), and runs the background jobs, such as bill pulls, the Jira sync, exchange rates and removing received records after 400 days. Sign-in runs inside it too: magic link by email, and OIDC on the [Enterprise plan](/self-hosting/enterprise). |
| Postgres | All data lives in one Postgres database. See [Postgres](#postgres). |
| Email | Any SMTP server, for sign-in links, invites and the request to submit. |

## Getting started {#steps}

<div class="note"><b>The 1.0 image and these pages.</b> The <code>:1.0</code> image is the service of tc 1.0.0, built on 18 December 2026, with the data model these pages describe. These pages follow <code>:main</code>, which the hosted service runs, so what changed since is on <code>:main</code> only: without a mail server, for example, <em>Show link</em> for invites and invite links that sign the person in. On both, the first person can <a href="/self-hosting/configuration#sign-in-without-mail">sign in without mail</a>.</div>

<ol class="steps">
  <li><b>Start Postgres and the service.</b><p>See <a href="#docker">Docker</a> below.</p></li>
  <li><b>Set your public URL, email and price table.</b><p>The price table is built in; add your own prices if you have them. See <a href="/self-hosting/configuration">Configuration</a>.</p></li>
  <li><b>Point the local tools at it.</b><p><code>tc connect https://tc.example.com</code>, and the telemetry endpoint at <code>https://tc.example.com/api/v1/ingest/otlp</code>.</p></li>
</ol>

## Docker {#docker}

```yaml
# compose.yaml
services:
  tokencontroller:
    image: ghcr.io/tokencontroller/tokencontroller:1.0
    ports: ["8080:8080"]
    environment:
      DATABASE_URL: postgres://tc:secret@db/tc
      TC_PUBLIC_URL: https://tc.example.com
      TC_SECRET_KEY: change-me # at least 32 random characters, such as from openssl rand -hex 32
      TC_SMTP_URL: smtp://user:pass@mail.example.com:587 # or leave it out to try the instance without mail
    depends_on: [db]
  db:
    image: postgres:17
    environment:
      POSTGRES_USER: tc
      POSTGRES_PASSWORD: secret
    volumes: ["pgdata:/var/lib/postgresql/data"]
volumes:
  pgdata:
```

```sh
docker compose up -d
```

The service listens on port 8080; put a reverse proxy with TLS in front of it. The person who signs up creates the organization and becomes its org manager. Without a mail server, the first sign-up's link is in the service's log; see [Sign-in without mail](/self-hosting/configuration#sign-in-without-mail). Behind a TLS-inspecting proxy, see [A company certificate authority](/self-hosting/configuration#company-ca). Every variable is listed under [Configuration](/self-hosting/configuration).

## Postgres {#postgres}

Postgres 15 or newer. A managed database from your cloud works as well as your own. Besides the event log, Postgres keeps what each usage endpoint received, for 400 days. Content text such as prompts and transcripts is removed on arrival unless an organization switches keeping it on, so messages and received records stay small, and a 150-member organization may fit in a small database instance.

## Upgrades and backups {#upgrades}

```sh
docker compose pull
docker compose up -d
```

The service updates the database schema when it starts. Read the [changelog](/changelog) before a new major version.

Only the Postgres database holds state, so backing it up backs up everything. The [raw export](/report/exports#raw-export) is a second copy of the event log in plain JSON, without the received records.

## Support {#support}

Community support on GitHub. With a support contract, a self-hosted instance becomes an [Enterprise plan instance](/self-hosting/enterprise). The service is AGPL-3.0; see [Open source and licenses](/reference/open-source).
