---
description: Rules for worker and coordinator behavior and for the code that chooses which behavior runs a task.
paths:
  - "crates/agents/**"
  - "crates/application/src/agent/**"
---

# Worker and coordinator rules

A live check of a change here: [live-check-delegation](../skills/live-check-delegation/SKILL.md).

- Before planning a change to which behavior runs a task, read that behavior's build-time shape checks (`validate_task_shape` in `worker/context.rs`, `CoordinatorBuildError`). Reason: they encode the current routing and refuse a new shape.
- Before relying on a field that carries state into an agent's next attempt (`retry_feedback`, `brief`), grep `crates/agents` for its readers. Reason: the runtime wrote `retry_feedback` and no worker read it, so review findings never reached a retry.
