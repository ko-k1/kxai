# Curation

Run when the gate prints `curation due` (every 7 days or 10 tasks) or `Learned` holds 10 lessons. Modeled on the Hermes curator: evidence first, only agent-made skills can be retired — and here every outcome is a proposal for the user to approve.

1. Read the evidence:
   ```powershell
   python .agents/skills/improve-agents/scripts/loop.py status
   ```
2. Turn each suggestion into a proposal with `loop.py propose change "<file>: <exact change> — <evidence>"`:

   | Suggestion | Proposal |
   |---|---|
   | `propose a revision or removal` — misled since its last change | fix the wording or the fact, or remove it |
   | `propose promotion` — a lesson that helped twice | move it into its owning rule file — or the AGENTS.md hard rules, if every task needs it — with a `Reason:` that names the evidence, and remove it from `Learned` |
   | `propose retirement` — unused for 30 days and 20 tasks | remove the lesson, or the agent-made skill and its routing row; git history keeps both |
   | no suggestion, but two lessons or agent-made skills overlap | merge them into one; a merged skill keeps every `references/`, `scripts/`, or `assets/` file it needs |

3. Pinned items are never proposed for retirement: skills without `origin: agent`, and all rules. Propose patches for them instead; propose removing a rule only when tooling now enforces it or what it names no longer exists.
4. Journal the pass — this entry restarts the curation clock:
   ```powershell
   python .agents/skills/improve-agents/scripts/loop.py log "<what was proposed>" --kind curate --changed <proposal IDs>
   ```
5. `python scripts/check_agent_files.py` must pass, and your final message lists every proposal with its ID.

When the user approves a change proposal, apply exactly that change, then clear it with `loop.py approve P<n>`; the journal records the review.
