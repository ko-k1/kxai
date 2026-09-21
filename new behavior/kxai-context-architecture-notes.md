# kxai — Context & Reasoning Architecture Notes

Working design notes for kxai's context-retrieval and task-routing architecture, drawn from an architecture discussion. Several points below are open questions, not final decisions — marked explicitly. This doc is meant as internal reference for further design/implementation work, not a finished spec.

## 1. Context retrieval: graph-based, not string-level

**Decision:** Use an LSP-like graph structure — modules, functions, classes linked by call/reference relationships — for issue-to-code context retrieval, instead of string-level diff/token search.

**Why:**
- String-level search is noisy: similar identifiers or syntax in unrelated modules produce false matches, and it's weak against renames/refactors.
- A graph defines symbolic distance between nodes, so retrieval can be scoped ("only read nodes within N hops of the entry point") instead of an unbounded search.
- Smaller, more targeted context improves scaling to large repos (monorepos).

**Status:** Skeleton package/lib plus docs already exist inside kxai for this mechanism. It underlies both the "semantic world" system and kxai's strength on security-investigation tasks.

## 2. Why this matters for security investigation

Vulnerability investigation is fundamentally call-graph and data-flow tracing: who calls this function, how far does a given input propagate. With the call graph and data flow already materialized as a graph, taint-tracking-style questions can be answered as graph queries instead of requiring the model to infer call relationships from scratch on every investigation.

## 3. Issue → node mapping: reasoning step over embedding similarity

**Decision:** Don't rely on pure vector/embedding similarity for mapping issue text to graph nodes.

**Why:** Embedding-only matching is a blackbox — there's no way to justify after the fact why a particular node was selected. In a security-investigation context, that's a real problem for auditability.

**Approach:** Insert an explicit reasoning step, so the system can articulate *why* a given function/node is linked to a given issue, rather than just returning a similarity score.

**Implementation note:** This reasoning logic is spread across several interlocking sub-lib modules/processes rather than one linear pipeline — currently hard to summarize as a single flow diagram. Treated as known complexity, not yet simplified.

## 4. Model-agnostic by design

**Goal:** Keep domain logic (graph construction, traversal, reasoning scaffolding) in the harness/graph layer. Use the underlying LLM only for reasoning over that structure, not for holding the structure itself.

**Why:** Avoids lock-in to one model's specific inference characteristics. Explicitly positioned against Codex's semantic system and Claude Code's ecosystem strength — both of which carry some degree of model-specific optimization. If the logic lives in the graph layer, swapping the underlying model later shouldn't require rebuilding the context/reasoning system.

## 5. Git service (Lore) takes the opposite approach

The Git/VCS service (Lore-based) is deliberately the inverse of the TUI agent: a dedicated small model trained on vector-based embeddings, optimized for speed rather than depth.

**Rationale:** This path runs on frequent, latency-sensitive triggers (e.g. push / receive-pack hooks), where reasoning-heavy graph traversal isn't viable.

**Division of labor:**
- kxai (TUI agent) — infrequent, latency-tolerant, deep investigation → graph + reasoning.
- Lore (Git service) — frequent, latency-critical → lightweight embedding-based lookup, no reasoning step.

**Open question:** Train a small embedding model from scratch, or fine-tune an existing code-embedding model? Not yet decided.

## 6. Scope expansion beyond codebase/repo operations

Under reconsideration: kxai may need to generalize beyond codebase/repo operations to also handle binary files, general file-structure operations, and broader natural-language user requests — not just code-semantic tasks.

**Tension:** The graph-reasoning system is built around code-symbol semantics and doesn't naturally extend to binary files or pure filesystem operations (mv/rm/permission changes, etc.).
- Forcing every request through one pipeline risks: unnecessary latency (graph lookups triggered for tasks that don't need them), or spurious graph-style justification generated for tasks where it doesn't apply.
- Permission changes and binary placement can themselves be security-relevant, so even the "non-graph" path likely still needs some lightweight rule-based check — not zero scrutiny.

## 7. Routing: dynamic accumulation, not upfront classification

**Rejected approach:** A fixed upfront parser/dispatcher that classifies the whole request as graph-path vs. direct-tool-call-path before execution starts. Real requests are often mixed/step-by-step (e.g. "list the files, then deeply understand just one of them"), so a single upfront binary classification doesn't handle composite tasks well.

**Chosen direction:** Determine requirements dynamically during task execution, persisting them into a "semantic world dict" as the task progresses. This lets the agent mix graph-reasoning and direct-tool-call steps flexibly within a single task instead of committing to one path upfront.

**Open tension:** Even with dynamic accumulation, the very first tool call still needs some lightweight initial judgment before the dict has any entries. The real design question is whether that first judgment is treated as final, or as a provisional dict entry that later steps can revise.

**Open question:** Write granularity for the semantic world dict — incremental diff after every tool call, vs. batched writes at milestones (e.g. after a file read completes, after a grep completes). Not yet decided.

## Design priorities

UX and performance/accuracy are both first-order priorities — the goal stated is "appropriate response, appropriate processing" per request. This makes routing/dispatch accuracy a direct UX bottleneck: misrouting a simple task into the heavy graph-reasoning path costs latency; misrouting a code-understanding task into the lightweight path costs accuracy.

## Open questions (unresolved as of this writing)

1. Semantic world dict write granularity — per-call diffs vs. milestone batching.
2. First-action judgment — fixed decision vs. provisional/revisable dict entry.
3. Lore's embedding model — train from scratch vs. fine-tune an existing code-embedding model.
4. Concrete mechanism for choosing the first tool call when the dict is still empty.
