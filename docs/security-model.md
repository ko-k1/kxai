---
title: Security Model
tags: [security, capabilities, sandbox, isolation, prompt-injection]
related: [agent-model.md, repository-model.md, configuration.md, failure-mode.md]
glossary: [Capability Security, Sandbox, Prompt Injection, Threat Model, Capability Violation, Deny by Default]
priority: required
reading_order: 5
---

# Security Model

## Design Principle

AI agents should **never have unrestricted access** to the system or codebase. Every agent operates within a strict capability boundary. The system trusts no agent — every action is validated, logged, and bounded.

## Threat Model

| Threat | Description | Severity |
|--------|-------------|----------|
| Runaway modification | Agent modifies files outside its scope | Critical |
| Accidental deletion | Agent deletes files it shouldn't | Critical |
| Prompt injection | Malicious input hijacks agent behavior | High |
| Bad refactor | Agent introduces logical errors or security vulnerabilities | High |
| Resource exhaustion | Agent consumes excessive tokens/time | Medium |
| Data exfiltration | Agent sends code or data to external LLM | Medium |
| Hallucination chain | Agent's incorrect output cascades to other agents | Medium |

## Capability Security

Every agent has an explicit capability set that is **enforced at the system level**, not dependent on the agent's compliance.

### Capability Definition

```rust
struct Capability {
    // Resource pattern this applies to
    resource: ResourcePattern,  // "api/**", "db/migrations/*"
    // Allowed actions
    actions: Vec<Action>,       // Read, Write, Delete, Execute
    // Optional constraints
    max_size: Option<u64>,      // Max file size to modify
    max_files: Option<u64>,     // Max files to touch
    requires_approval: bool,    // Human approval needed
}
```

### Default Capability Assignments

```
Root Coordinator:
  can: **                         (anything, but delegates to leads)
  requires_approval: architecture decisions

Domain Lead:
  can: domain/**                  (full access to its domain)
  can: dependencies/**            (read-only for deps)
  requires_approval: cross-domain changes

Worker:
  can: task-assigned-files/**     (exactly the files in task scope)
  can: direct-dependencies/**     (read-only for dependencies)
  cannot: out-of-scope/**         (denied by default)

Reviewer:
  can: assigned-changes/**        (read-only for review scope)
  cannot: modify                  (explicitly denied write)

Tester:
  can: tests/**                   (full access to test dir)
  can: relevant-src/**            (read-only: only sources touched by tests)
```

### Enforcement Points

Capabilities are enforced at:

1. **Repository layer** — `Repository::read_file` and `Repository::write_file` check agent capabilities before any I/O
2. **Runtime layer** — `AgentRuntime::spawn` validates capability assignment against task scope
3. **Network layer** — Any external API call from an agent is subject to capability check
4. **Execution layer** — Shell commands spawned by agents are checked against allowed command patterns

### Capability Violation Response

```rust
enum ViolationResponse {
    Deny(String),                // Block + log
    LogAndAllow(String),         // Allow but record for audit
    EscalateToHuman(String),     // Ask human to decide
    TerminateAgent,              // Kill the violating agent
}
```

## Sandbox Isolation

Workers execute in progressively stronger isolation:

| Level | Method | Isolation | Use |
|-------|--------|-----------|-----|
| 0 | In-memory | None | Unit tests |
| 1 | Temp directory | File-level | Local dev, trusted code |
| 2 | Git worktree | Branch-level | Normal operation |
| 3 | Container | OS-level | Production, untrusted code |
| 4 | Firecracker microVM | Hardware-level | External/untrusted agents |

### Sandbox Rules

- Workers cannot access files outside their assigned snapshot
- Workers cannot make network calls (unless explicitly permitted)
- Workers cannot persist state between invocations
- Workers cannot read other workers' snapshots or workspaces
- Worker temp directories are cleaned after completion or timeout

### Container Sandbox (Level 3)

```dockerfile
# Example: Rust worker container
FROM rust:latest
RUN apt-get update && apt-get install -y git
COPY --read-only /repo /repo:ro
WORKDIR /workspace
# No network access
# No access to host filesystem
# Limited CPU and memory
```

## Prompt Injection Prevention

Prompt injection is the #1 security risk for AI agent systems. Defense layers:

### 1. Input Sanitization

- User-provided content (task descriptions, code) is wrapped in delimiters
- Instructions are separated from data in the prompt
- System prompt cannot be overridden by user content
- Suspicious patterns (base64, escaped instructions) flagged

### 2. Output Validation

- AI output is validated against expected schema before any action is taken
- File paths in output are checked against agent's capability scope
- Shell commands are compared to allowed command list
- Suspicious output triggers escalation

### 3. Architecture-Level Defense

- Agent never gets raw shell access — all actions go through capability enforcement
- Agent cannot modify its own capability boundary
- Agent cannot read other agents' memory or state
- Agent cannot spawn other agents (only coordinator can)
- Agent cannot escalate privileges

## Secure Defaults

1. **Deny by default** — Agents have zero capabilities at spawn. Capabilities are explicitly granted.
2. **Least privilege** — Workers get only the capabilities needed for their specific task.
3. **Isolation** — No agent touches another agent's state.
4. **Audit** — Every capability check is logged.
5. **Ephemeral** — Workers are destroyed after task completion.
6. **Human approval gates** — Architecture changes, API breaks, and security-sensitive operations require human sign-off.

## Secrets Management

- No agent receives API keys, database credentials, or secrets directly
- The LLM adapter injects API keys at the transport layer, not in the prompt
- Repository abstraction strips secrets from AI-visible code if needed
- Environment variables with secrets are not passed to worker processes

## Audit Trail

Every security-relevant event is recorded:

```
Event Type                    | Recorded
Capability check (pass)       | Agent ID, resource, action
Capability check (deny)       | Agent ID, resource, action, reason
Prompt injection attempt      | Agent ID, input excerpt, pattern matched
Sandbox escape attempt        | Agent ID, command, blocked
Human approval requested      | Agent ID, action, approver
Human approval granted/denied | Agent ID, action, approver, decision
Agent termination             | Agent ID, reason, resource cleanup
```

## Security Boundaries Diagram

```
                    ┌──────────────────────┐
                    │   External Network    │
                    └──────────┬───────────┘
                               │ (API calls)
                    ┌──────────▼───────────┐
                    │   LLM API Gateway    │   API key injection
                    │   Rate limiting      │   Request/response audit
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
                    │   Coordinator         │   Capability enforcement
                    │   Agent Runtime       │   Isolation management
                    └──────────┬───────────┘
                               │
              ┌────────────────┼────────────────┐
              ▼                ▼                ▼
     ┌──────────────┐  ┌──────────────┐  ┌──────────────┐
     │   Sandbox    │  │   Sandbox    │  │   Sandbox    │
     │  Worker #1   │  │  Worker #2   │  │  Reviewer    │
     │ (ephemeral)  │  │ (ephemeral)  │  │ (read-only)  │
     │ can: api/**  │  │ can: db/**  │  │ can: any (R) │
     └──────────────┘  └──────────────┘  └──────────────┘
```
