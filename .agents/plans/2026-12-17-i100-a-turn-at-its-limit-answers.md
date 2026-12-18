# I-100: a turn at its limit answers with what it found

Status: complete — 2026-12-17 (S1–S4 done, T-432 to T-435; I-100 closed)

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
- 2026-12-17 — Approved by the user with S2 ("approve I-100 with S2, start
  S1"). S1 (T-432) plan, under the approval:
  - The last call keeps its tools declared and asks for no tool call:
    `LlmRequestContext::text_only`, copied by `prepare_conversation` to
    the provider request's `Conversation::text_only` (as
    `reasoning_effort` is), sent as `tool_choice: "none"` (OpenAI-
    compatible), `{"type": "none"}` (Anthropic), and
    `function_calling_config.mode = "NONE"` (Gemini). WHY not omitting
    the tools: the side question's comment records that a request with no
    tools cannot carry tool calls on every provider, and a declared tool
    list keeps the request's prefix, so LM Studio's prompt cache holds.
    Neither type is on the wire or persisted: the protocol's mirror has
    its own fields, and the core chat `Conversation` is not serialized.
  - Probed live before building (four direct requests per provider):
    LM Studio `qwen4-35b-a3b` and Kilo nemotron accept a request whose
    history holds a tool call with `tool_choice: "none"`, and answer in
    text; told to call a tool, both called it under `auto` and made no
    call under `none`, where nemotron wrote the call as text
    (`<function_calls><invoke name="read_file">…`), which a turn would
    show as text. The model loaded for the probe was unloaded.
  - `ToolLoopConfig::with_final_answer(prompt)`: on the last allowed call
    the request carries `text_only` and the prompt as a last user message
    that is never added to the conversation; the outcome is the answer,
    then `max_turn_message` (skipped when empty), `hit_turn_limit` true;
    a call in that answer is not run and is dropped from the kept message.
  - The chat turn sets it; agents set it with their "answer now" text and
    an empty `max_turn_message`, since their report adds its own stop line.
  - Tests, each seen failing first: the flag reaching the provider
    request; each adapter's body; the loop's last request, outcome, and
    dropped call; the chat turn's and an explorer's answer at the limit;
    the linked `loop_guards.rs` tests migrated (the last call reads
    nothing and the fixture answers a `tool_choice: "none"` request in
    text, so 248 reads, 246 refused), seen failing with the option unset.
- 2026-12-17 — S1 done (T-432); the record is in the task. One change
  from the plan: the last call sends a copy of the conversation's context
  with `text_only` set, not the context itself, after a test showed a
  failed last call left the flag set on it. A message joined during the
  last call is given back when the turn closes its inbox, as at the limit
  before. Next: S2, a run of refused repeats brings the last call forward.
- 2026-12-17 — Feedback checkpoint: after S1's report showed what `ask`
  prints at the limit, the user: "continue"; the prompt and note kept.
  S2 (T-433) plan, under the approval:
  - N = 3 (`MAX_REFUSED_REPEATS`): after 3 calls in a row refused as
    repeats (so 5 identical calls, 2 run), the next model call is the last,
    asking for text as S1's does. WHY 3: each refusal tells the model to
    use the last result, change the call, or answer, and three in a row
    show it is not; opencode v1 acted at 3 identical calls.
  - Only a call refused as a repeat counts; any other call (one that runs,
    an unknown tool, one refused for another reason) resets the count, so
    a turn whose calls keep failing still runs to its limit, as A5 chose.
  - `ToolLoopConfig::with_repeat_stop(after, prompt, message)`: its own
    prompt and message, since "reached its limit" would be false;
    `ToolLoopOutcome::stopped_repeating` for callers; an agent's report
    says it stopped at "one call refused 3 times in a row".
  - The chat turn and its agents set it; a worker does not.
  - Tests, each seen failing first: the loop (3 refusals bring the last
    call forward; a changed call resets the count); the chat turn's
    repeated-call test migrated (it ran to 250, now 6 requests and the
    answer); an explorer repeating one read; the linked `REPEAT:` test
    migrated (write, 5 reads, 3 refused, the answer).
- 2026-12-17 — S2 done (T-433), as planned; the record is in the task.
  Next: S3, live (P11 three times on LM Studio and Kilo, P1–P10 once on
  LM Studio).
- 2026-12-17 — S3 done (T-434): P11 3 of 3 on LM Studio and on Kilo, none
  reaching a stop; P1–P10 passed on LM Studio in 859 s. Added within the
  slice, as no live run looped: a turn told to repeat one read, which
  answered after three refusals on both providers. Next: S4, the review
  of the Initiative's whole implementation.
- 2026-12-17 — S4 done (T-435): the review fixed two findings (a message
  the user sends into the turn starts the refused count again; the repeat
  prompt says what happened), each with tests seen failing first. The
  exit criteria are evidenced; I-100 closed.
