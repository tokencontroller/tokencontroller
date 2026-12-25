---
title: "CI agents and the GitHub Action"
description: "Report what agents spend in CI with the GitHub Action, which tags that cost gets, and whose messages they are."
---

Some agents run without a person: a PR review bot, a nightly dependency update, a cloud agent. The GitHub Action reports what they spend in GitHub Actions. It installs `tc` on the runner and reports the Claude Code and Codex session files the job wrote. On another CI system, `tc submit` with a service token in `TC_TOKEN` does the same; see [In CI and scripts](/reference/cli#scripts). Other agents report through the [token entries endpoint](/collect/token-entries).

## Set up {#setup}

```yaml
# .github/workflows/review.yml
- uses: anthropics/claude-code-action@v1
  with:
    anthropic_api_key: ${{ secrets.ANTHROPIC_API_KEY }}
- uses: tokencontroller/tokencontroller/packages/github-action@v1
  if: always()                                  # report a failed run too
  with:
    project: shop
    feature: ${{ steps.plan.outputs.feature }}  # optional
    tags: client=acme                           # optional, tag names your organization has
    token: ${{ secrets.TOKEN_CONTROLLER_TOKEN }}
```

Put the step after the one that runs your agent, in the same job, so it finds the session files that step wrote. `if: always()` reports what a run that failed or timed out spent too; without it, the step is skipped when the agent's step fails. Any agent step works the same way, such as [claude-code-action](https://github.com/anthropics/claude-code-action) above, `claude -p` or `codex exec`. claude-code-action's own outputs `execution_file` and `session_id` are not needed: `tc` reads the session files on the runner.

| Input | What it does |
| --- | --- |
| `token` | A service token (`tc_svc_…`), created in the web app under _Settings_. Required. |
| `project` | The project of this job's work. Wins over a rule on the repository. |
| `feature` | The feature of this job's work. Wins over every rule. Without it, `TC_FEATURE` set by an earlier step is used. |
| `tags` | Any other tags, as `name=value`, separated by commas, spaces or new lines. Each name must be a tag of your organization, such as `client`; a value may be new. A name it does not have fails the step, so add it under [Tags](/account/tags) first. |

A value your organization does not have yet, such as `client: acme` the first time, still counts as sent. The step's log says so, `client: acme is new, and counted as sent`, and someone with assign can add it under [Tags](/account/tags) to give it defaults, such as the client of a project.
| `url` | The address of a self-hosted instance. Leave it out for the hosted service. |

The output `messages` says how many messages the step reported, and the job summary says it in a line.

## What it sends {#sends}

The Action runs `tc submit` on the runner, so it sends what [`tc` sends](/collect/cli#sends) from the session files the job wrote, and no prompt text. It adds what the job itself knows, as signals: the repository, the branch, and the pull request's number and title. Claude Code with an API key, as CI usually runs it, records no sign-in and no provider, so its messages get their contract from a rule, such as one on the agent name, or from their project's default; otherwise they wait in the [review list](/attribute/review).

## Whose messages CI cost is {#ci}

The person who created the service token is the person of every message reported with it, usually the tech lead who set up the agent. Their attributes travel with the messages. The messages count in reports as they arrive. They also wait, open, under that person's _Check and submit_ in the web app, since a service token reports and never submits; that person submits them with their own sessions, which only matters when your organization approves submissions. Messages that reached no contract are asked about there once per agent, under [Which contract](/attribute/review#contract). How to hand an automation over is under [Grants and roles](/account/roles#person).

## Which tags CI cost gets {#placing}

- A feature given to the Action, or set as `TC_FEATURE` by an earlier step, wins over everything else.
- A review of a pull request lands on the feature of that pull request, when a rule finds its key in the pull request title.
- The project named in the Action wins over a rule on the repository.
- CI work that matches no feature lands on the project, as project work.

<div class="note"><b>Example.</b> A review bot reviews a pull request for KD-214. The cost shows on KD-214 as direct cost, and its person is the tech lead who runs the bot. The feature's assignee is not charged for it. In the <a href="/concepts#month">worked month</a>, the review bot's session S3 found no feature and sits on Shop as project work, with Tom as its person.</div>

The full order is under [Rules](/attribute/rules#order).
