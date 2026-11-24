# Resume and suspend (I-051 S1)

Status: complete — design decided 2026-11-24 (T-230) as [ADR-0017](../../docs/adr/0017-interrupted-work-resumes.md); S2 onward build it.

## What exists

- **Worker checkpoints** ([execution runtime](../../docs/core/execution-runtime.md#resuming-an-interrupted-worker)): a code worker saves its conversation, restored edits, budget, handoffs, and dispute rounds after every completed model turn; `task retry` resumes from it when the edited files still hash as recorded. This is the real resume state.
- **Task records**: at start, every unfinished task returns `Failed (interrupted)`; nothing runs again on its own, because "no chat turn waits for the task anymore, and its human-gated commit would have no one to ask".
- **Execution snapshots**: one per running agent, saved on every lifecycle move and deleted at the next start; nothing reads them. `suspended` and `resuming` are valid states that nothing uses.
- **Conversations** (ADR-0015): a turn running at the stop is stored `interrupted`; it can be retried only if it called no tool, so a turn that delegated cannot.
- **Provider outages**: a turn and `run_coding_task` each wait 30 s, 60 s, 60 s, then fail; the task's checkpoint is kept.

The gap is not the resume state (checkpoints have it) but that nothing **starts** a resume, nothing receives its result, and the snapshots and the two states are dead weight.

## Proposed design

1. **Snapshots become the resume index; checkpoints stay the resume state.** At start, a snapshot left by a crash or a stop names an agent that was running. The runtime moves it `resuming`, and then either `running` again from its task's checkpoint (a code worker whose edited files are unchanged) or `failed` with the reason (no checkpoint, a coordinator, files changed). The snapshot never copies the conversation (ADR-0014: references, not copies). No snapshot format change: its `task_id` and `lifecycle_state` are enough. The task record's `Failed (interrupted)` at start is then written only for tasks that did not resume.
2. **The result goes back to the conversation that delegated.** The interrupted turn stays `interrupted`. When a resumed task ends, the daemon appends a notice to that conversation (the task, its outcome, its files), and clients that follow the conversation see it live. The next turn's model sees it as data. Persisted change: the conversation record gains a `notice` message kind (asked under Decision R).
3. **A human gate after a restart becomes a typed prompt in that conversation**, answered by the user in any client or by its unattended policy, as a running turn's gate is today. With no conversation (a CLI `task submit`), the task waits for `task approve`, as today.
4. **Provider outages suspend instead of failing.** After the three cooldowns, the task (and the turn waiting on it) moves `suspended`. The daemon probes the provider every 60 s and moves it `resuming`, then `running`, from its checkpoint when a probe answers, for at most 30 minutes; after that it fails as today. A human pause (`agent.steer` interrupt) also shows as `suspended`. Wire change: `AgentLifecycleChanged` already carries any `LifecycleState`, so none is needed; clients show the two states.
5. **Bounds**: at most one automatic resume per task per daemon start, and none if it was itself a resume that crashed (no restart loop); `koteli-cli task retry --fresh` is unchanged.

## Decisions for the user

- **R (resume)**: (a) resume interrupted code workers automatically at start and post the outcome to the conversation (recommended); (b) also resume the interrupted turn itself, so the chat model gets the task result as its tool result: more faithful, but the record must keep the turn's partial messages (a bigger persisted change); (c) keep `task retry` manual and only mark resumable tasks.
- **S (suspension)**: provider outages suspend for up to 30 minutes, then fail (recommended); or no runtime suspension beyond today's human pause.
- **P (persisted)**: the conversation record's new `notice` message kind, read by older daemons as an unknown field (refused, per the record's rules): accept with a migration note, as earlier record fields were.

## Slices after S1

S2 resume at start (seen live: kill the scratch daemon mid-task, start it, the task merges and its conversation gets the notice); S3 suspension (seen live: the stub answers 503 past the cooldowns, then recovers); S4 ordered plan steps; S5 the container repository and Podman.

## User's decisions

Recorded 2026-11-24: **R** (a) auto-resume code workers at start and post the outcome to the conversation; **S** provider outages suspend for up to 30 minutes, then fail; **P** accept the conversation record's `notice` message kind with a migration note.
