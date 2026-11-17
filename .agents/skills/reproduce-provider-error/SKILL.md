---
name: reproduce-provider-error
description: Reproduces a model provider's HTTP error (a 4xx a gateway or provider returned to koteli) with a few direct requests, to find the exact request shape it refuses before changing an adapter. Use when a live run or a user reports a provider error koteli's offline tests do not show, and the user has approved live calls.
metadata:
  origin: agent
---

# Reproduce a provider error

Ends with the smallest request shape the provider refuses, its verbatim error, and a passing variant, so debug-issue can pin a regression test and prove the fix where it failed. It finds the shape; debug-issue owns the fix.

1. Ask the user before any live call, naming the profile, model, and how many calls; a free model can still hit a usage limit (429).
2. Correlate before guessing: in the run's scorecard or `task stats`, note what the failing runs share (push-backs, retries, which call failed) against the runs that passed; that names the turn to replay.
3. Resolve the profile's key without printing it: `agents.toml`'s `api-key` is usually a `$env:NAME` reference; read `NAME` from the environment, else from `~/.koteli/.env`, inside the script only.
4. Write a short script in the session scratchpad that makes one real call to get a genuine assistant turn (its `reasoning`, `reasoning_details`, `tool_calls`), then replays it in labeled variants, one field changed each (content empty or not, tool calls or none, each reasoning field with and without), printing status and the first 500 characters of each answer.
5. Keep the variant that fails with the reported error verbatim and the nearest one that passes, then hand both to debug-issue.
6. Verify the fix through koteli's own backend: a throwaway `#[ignore]` test that sends the failing conversation with the real adapter, run with the fix and with it reverted, then removed before commit.

## Gotchas

- The obvious shape may pass: a reasoning-plus-tool-calls turn with empty content passed every variant; the refused one was a reasoning-only answer replayed after a push-back. Correlate first.
- Each Bash call starts a fresh shell from the profile: an `export` does not carry over, so read the key in the same command or script that uses it.
- Print answers with `or` fallbacks: a passing reply often has `content: null` with a tool call.
