# I-100: a turn at its limit answers with what it found

Status: draft — 2026-12-17 (proposed in `dev/now.md`, awaiting the user)

## Goal

A chat turn or an agent that reaches its limit of model calls ends with an
answer the model wrote from what it found, followed by a one-line stop
note. Today it ends with the stop note alone, so a model that loops on one
call spends the whole limit and answers nothing.

## Evidence

- I-099 S2, P11 on LM Studio `qwen4-35b-a3b`, run 3: FAIL at the limit,
  946 s, 7.99M tokens, 251 model calls. The model asked for the same
  whole-file `read_file` 243 times in a row; the repeat refusal
  (`MAX_IDENTICAL_TOOL_CALLS`, 2) turned away 241. The answer was
  `Stopped: this turn reached its limit of 250 model turns. What it
  changed is kept; say "go on" to continue.` and nothing the turn found.
- I-099 S1's smoke run 2 alternated two `grep_code` calls to the limit,
  9.34M tokens.
- The baseline's P11 run 3, P12 run 2, and I-091's P27 ended with no
  answer under the failed-rounds stop that I-098 S2 dropped (A5).
- I-098 A5, approved 2026-12-13: "Keep the refusal and its note; drop the
  stop, so a looping turn ends at its turn limit (50) or budget with what
  it found." The limit was later corrected to 250; the answer at it still
  holds nothing the turn found.

## References (read 2026-12-17)

| Harness | At its step limit | On repeated calls |
|---|---|---|
| opencode v2 (2.4.6) | An agent's `steps`: "On the final step, OpenCode removes tools and asks the model to summarize in text" (docs `agents.mdx`; the "CRITICAL - MAXIMUM STEPS REACHED … Respond with text only" prompt is in the binary). Unlimited by default. | v1 asked a `doom_loop` permission when "the same tool call repeats 3 times with identical input"; v2's docs: "`doom_loop` and `lsp` are not current V2 Core permission actions." |
| Claude Code 2.1.349 | `--max-turns` ends with an error ("Reached max turns"), no answer. | In auto mode it stops "after its actions were refused many times in a row" (a denial count), not on identical calls. |
| Codex 0.174 | No limit or check found in its binary. | None found. |
| pi 1.8 | None found in its bundle. | None found. |
| koteli agents (`explore`, `change`) | Told to "answer now" two calls before their limit, their later calls refused unrun; their tools stay offered. | The same repeat refusal. |

The shape taken: opencode v2's last step. A last call with no tools cannot
be spent on another tool call, which a looping model otherwise makes.

## Scope

- In: `crates/core/src/tool_loop.rs` (the last allowed call: no tools, the
  answer prompt, the outcome's text), `crates/core/src/chat.rs` (the chat
  turn takes it up; the stop note follows the answer),
  `crates/application/src/daemon/chat/subagents.rs` (an agent's last call
  takes it up), each provider adapter's request with no tools after tool
  calls (checked, changed only if its API refuses it), the fixture model
  and a linked test, `docs/agents/conversational-agent.md`
  (continuation limits), `dev/gaps.md`, `CHANGELOG.md`.
- S2, only if chosen: after N refused repeats in a row the next call is
  the last.
- Out: limit values; a guard for alternating calls; a worker's loop; the
  repeat refusal's value; client changes beyond the answer's text.

## Behavior and compatibility

The answer at a turn's limit changes from the stop note alone to the
model's text, then the stop note. `ToolLoopOutcome::hit_turn_limit` stays
true, so callers that act on it (the agent's `stopped`, the worker's
failure) are unchanged. No wire, persisted, config, or CLI change. A new
`ToolLoopConfig` option in `koteli-core` is additive: callers that do not
set it keep today's loop (asked with the proposal).

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| The last allowed request carries no tools and the answer prompt | unit, `tool_loop` | a recording backend sees `tools = []` and the prompt on call N only / without the option, call N carries the tools |
| The outcome at the limit is the model's text, then the stop note | unit, `chat` | a scripted model repeating one call answers "found X" on the last call → final content holds both / the same script without the option → the note alone |
| A model that answers the last call with a tool call | unit | the call is not run; the stop note alone |
| An agent's last call carries no tools | unit, `subagents` | as above, for `explore` |
| A looping turn on the real daemon path answers | linked, fixture model | the fixture repeats `read_file`; `koteli-cli ask` prints the fixture's last text / sabotaged option → the note alone |
| Each adapter accepts a request with no tools after tool calls | unit, adapters | the request body each sends; any whose API refuses it keeps the tools declared with tool choice `none` |
| S2: N refused repeats bring the last call forward | unit and linked | after N refusals the next request has no tools / a changed call resets the count |

## Verification

Focused `cargo test` for `koteli-core`, `koteli-application`, and the
adapter crate; the linked test; the full gate. Live in S3: P11 three times
on LM Studio and Kilo, P1–P10 once on LM Studio. A live loop cannot be
forced, so S3 records whether any run reached its limit; the fixture test
is the evidence that a looping turn answers.

## Risks and rollback

- A provider refuses a request with tool calls in its history and no
  tools declared (Anthropic's Messages API does): S1 checks each adapter
  and keeps the tools declared with no tool choice where needed.
- A local model emits a tool call as text in its last answer: the answer
  is shown as text; S3 records it if seen.
- Rollback: the option is off by default; the callers stop setting it.

## Approvals needed

- The Initiative itself (`dev/now.md`, proposed).
- A new `ToolLoopConfig` option in `koteli-core` (additive).
- S2: whether a run of refused repeats brings the last call forward. That
  partly revisits I-098 A5, which dropped the stop after failed rounds.
  The last call would answer, where the dropped stop answered with the
  last error.

## Progress log

- 2026-12-17 — Proposed after I-099 closed. Sources read: `tool_loop.rs`
  (the repeat refusal, the limit's message), `chat.rs`
  (`turn_limit_message`), `subagents.rs` (`before_model_turn`, the "answer
  now" message), the conversational agent's continuation limits, I-098
  A5, the parity page's I-099 findings, and the references above. Next:
  the user's approval, and their choice on S2.
