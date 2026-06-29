---
title: Smart Compaction Architecture
tags: [compaction, pipeline, ccr, compression, headroom, opentoken]
glossary: [CCR, ContentRouter, PipelineStage, ReformatTransform, OffloadTransform, AutoTune, ProgressiveDisclosure]
---

# Smart Compaction Architecture

## Design Heritage

Kxai's smart compaction merges patterns from two open-source projects:

| Source | Key Contribution |
|--------|-----------------|
| [Headroom](https://github.com/chopratejas/headroom) | ContentRouter, CCR (Compress-Cache-Retrieve), trait-based two-phase pipeline, SmartCrusher, CacheAligner, net-cost mutation gate, TOIN cross-session learning |
| [OpenToken](https://github.com/MrGray17/opentoken) | 35-stage pipeline, pre-call rewriting, command-family routing, 0-risk conservative filtering, progressive disclosure, auto-escalation (lean/ultra/ceiling), LTSC + LZW, AST skeleton, dedup, TOON format |

## High-Level Architecture

```
 Tool Output / Messages
         │
         ▼
 ┌─────────────────────────────────┐
 │  PipelineOrchestrator           │
 │  ─────────────────────           │
 │  1. PreCall: rewrite commands    │
 │  2. Safety: redact + detect      │
 │  3. Reformat: lossless cleanup   │
 │  4. Route: detect content type   │
 │  5. Offload: CCR-backed compress │
 │  6. Progressive: escalate + disc │
 │  7. Advanced: LTSC + LZW         │
 │  8. Conservative: never inflate  │
 └──────────┬──────────────────────┘
            │
            ▼
 ┌────────────────────┐    ┌─────────────────────┐
 │  CCR Store         │    │  Session Memory     │
 │  (raw originals    │    │  (learnings.jsonl   │
 │   by BLAKE3 hash)  │    │   + memory.jsonl)   │
 └────────────────────┘    └─────────────────────┘
```

## Pipeline Phase Detail

### Phase 1: PreCall

Intercepts tool arguments **before execution** to reduce output at the source.

- **Command quiet-mode rewriting**: adds `--quiet`, `--silent`, `-q` flags to npm, yarn, cargo, pip, pytest, curl, docker, make, systemctl, git, etc.
- **Minified/generated file blocking**: blocks reads of `*.min.js`, `dist/`, `build/`, lock files
- **Size caps**: write > 50KB, edit > 20KB

### Phase 2: Safety (always first)

- **Secrets redaction**: 33+ patterns (AWS, GitHub, Stripe, Anthropic, OpenAI, etc.) in a single compiled alternation regex
- **Binary detection**: NUL byte scan in first 64KB (>3 NULs = binary)
- **Oversized suppression**: blocks output > 10MB

### Phase 3: Reformat (lossless, serial)

Lossless transforms that pack content denser without dropping anything. Runs serially; stops early when `reformat_target_ratio` is met.

- **ANSI stripping**: removes terminal color codes and control sequences
- **Thinking block removal**: strips `<antThinking>`, `<thinking>`, `<reasoning>`, `<scratchpad>` XML blocks
- **JSON cleanup**: removes null, empty, false, redundant values; strips timestamps, hashes, checksums
- **TOON conversion**: transforms JSON arrays of objects into tabular format (40-50% reduction)
- **Whitespace normalization**: collapses 3+ newlines, strips trailing whitespace, tabs→2 spaces
- **Path shortening**: replaces project-root prefixes with relative paths
- **Directory grouping**: collapses repeated directory paths in file listings (≥3 files per dir)
- **JSON key aliasing**: replaces long keys with short aliases + prepends legend comment
- **URL shortening**: strips query params + hash from URLs > 100 chars
- **Base64 stripping**: replaces `data:...;base64,...` with placeholder
- **Log noise normalization**: timestamps→`[TIMESTAMP]`, PIDs→`[PID]`, elapsed→`[X]ms`
- **Table whitespace minimization**: strips padding between `|` separators in CLI tables

### Phase 4: Content Routing

Detects content type and selects the compression pipeline. Uses **scored pattern matching** — each content type pattern has a weight; the type with the highest total score wins. File extension gets +10 boost.

| Content Type | Compression Candidates |
|---|---|
| `code` | secrets, whitespace, skeleton (AST extraction) |
| `json` | secrets, whitespace, json-sample, key-alias, SmartCrusher |
| `diff` | secrets, whitespace, diff-fold |
| `log` | secrets, whitespace, log-fold |
| `text` | secrets, whitespace, Kompress |
| `shell` | secrets, whitespace, skeleton |
| `csv` / `xml` / `yaml` / `html` | secrets, whitespace, type-specific |
| repetitive content | adds `dedup` |

### Phase 5: Offload (CCR-backed, parallel bloat estimation)

**Bloat estimation** runs in parallel via `rayon::par_iter` over all `OffloadTransform`s. Each calls `estimate_bloat()` — a cheap structural check. Offloads are gated by `score ≥ bloat_threshold`.

Then runs serially (each sees prior output):

- **Diff folding**: condenses context hunks: `... 14 context lines omitted`
- **Log folding**: collapses consecutive identical lines: `8 x error message`
- **Command-family filters**: routes to specialized pipeline based on detected family:

| Family | Filter Behavior |
|--------|----------------|
| `git` | status→extract changed/untracked; diff→keep file list + +/- lines; log→short hash + first line |
| `npm` | install→extract package counts + warnings; test→capture failures + top 5 |
| `cargo` | build→capture error[]/warning[] blocks, top 5 errors |
| `docker` | ps→keep IMAGE STATUS NAMES; images→REPOSITORY TAG SIZE; build→strip progress, keep errors |
| `pip` | RLE-collapse "Requirement already satisfied", strip Collecting/Downloading |
| `make` | strip `[N%]` compilation progress unless adjacent to warnings/errors |
| `test` | pytest→capture failure blocks; go test→extract FAIL lines + summary |
| `fs` | ls→separate dirs/files, cap; find→filter noise dirs, group; tree→limit depth |
| `grep` | keep context lines, dedup matches |
| `generic` | stack trace→keep top + bottom; df/free/ps→keep essential columns; head+tail slicing |

- **JSON statistical sampling**: for large JSON arrays, sample statistically significant subset
- **SmartCrusher**: column-aware JSON array compression with relevance scoring, outlier detection, field-level statistics
- **AST skeleton extraction**: for code files > 50 lines, extract function/class/type signatures, drop bodies
- **Cross-call dedup**: Jaccard similarity (≥0.85 threshold), adaptive window (8-64 calls), content hashing
- **Repetition folding**: detect runs of identical lines and alternating 2-line patterns (ABABAB)

### Phase 6: Progressive Compression

**Auto-escalation**: ratchets compression as context fills:

| Fill % | Level | Actions |
|--------|-------|---------|
| 0-50% | `off` | No additional compression |
| 50-75% | `lean` | Drop 35+ filler words, 40+ synonym replacements |
| 75-85% | `ultra` | LEAN + low-information sentence removal, phrase→arrow, list→table |
| 85%+ | `ceiling` | ULTRA + head(10)+tail(5) truncation for >30 line outputs |

**Progressive disclosure**: content > 5 lines or > 512 bytes → offloaded to temp file. Returns: `[N lines, NKB]\nFull output offloaded. Use "kxai fetch <id>" to retrieve.` Files > 1 hour old are deleted.

### Phase 7: Advanced Compression (family-gated by auto-tune)

**LTSC (Lossless Token Sequence Compression)**: LZ77-style sliding window (2-512 chars), max 80 dictionary entries. Meta-tokens `$1`, `$2`... replace repeats with dictionary. Skips inputs > 50KB.

**LZW-style token substitution**: minimum substring 8 chars, max 120 chars. Fast pre-check samples ~500 positions — if < 3% repeat, skips O(n²) scan. Max 30 dictionary entries.

Both are family-gated by auto-tune metrics — if a family consistently yields no savings, heavy stages skip.

### Phase 8: Conservative Filter (always)

Every stage is followed by `conservativeFilter(original, filtered)`:
- Compare estimated BPE token counts (not raw char length)
- If a stage inflates tokens, revert to original
- **0-risk principle**: compression can never regress quality

## CCR (Compress-Cache-Retrieve)

When offload transforms drop data, originals are stashed in the CCR store keyed by BLAKE3 hash.

```
store.put(hash, original_payload)
→ compressed output contains: <<ccr:HASH>>
→ LLM retrieves via read_compacted_log tool
```

### Store Backends

| Backend | Use Case |
|---------|----------|
| InMemoryCCR | Process-local, DashMap + FIFO LRU. Test default. |
| SqliteCCR | Production default. WAL-mode, prepared statements, lazy TTL purge. |

### Key Design

- `compute_key(payload)` → BLAKE3 → first 24 hex chars (96 bits)
- `marker_for(hash)` → `"<<ccr:{hash}>>"`
- Default TTL: 300 seconds (5 minutes)
- Default capacity: 1000 entries

## Pipeline Orchestration

### Entry Point: `PipelineOrchestrator::run()`

```rust
pub struct CompressionContext {
    pub session_id: Uuid,
    pub message_count: usize,
    pub token_usage: u64,
    pub max_tokens: u64,
    pub config: PipelineConfig,
}

pub struct PipelineConfig {
    pub reformat_target_ratio: f32,    // stop reformat early
    pub offload_bloat_threshold: f32,  // gate offloads
    pub protect_recent: usize,         // messages to keep full-fidelity
    pub enable_precall: bool,
    pub enable_progressive: bool,
    pub enable_ltsc: bool,
    pub enable_lzw: bool,
    pub min_tokens_to_compress: u32,   // skip tiny inputs
}
```

### Stage Execution Pattern

```
1. REDACT_SECRETS     → always first
2. DETECT_BINARY      → gate: NUL bytes > 3
3. SUPPRESS_OVERSIZED → gate: > maxOutputBytes (10MB)
4. STRIP_THINKING     → always
5. STRIP_ANSI          → always
6. SKIP_CHECK          → gate: short clean output (< 15 lines AND < 5000 chars)
7. REFORMAT_CHAIN     → serial, stop at target_ratio
8. ROUTE_CONTENT      → detect type → select pipeline
9. FAMILY_FILTER      → command-family specific
10. OFFLOAD_CHAIN     → parallel bloat est., serial execution
11. AUTO_ESCALATE     → gate: context fill %
12. PROGRESSIVE       → gate: output > 5KB or > 5 lines
13. LTSC              → gate: family-gated by auto-tune
14. LZW               → gate: family-gated by auto-tune
15. CONSERVATIVE      → always: never inflate
16. CCR_CACHE         → always: store originals by hash
```

## Auto-Tuning

Per-family compression effectiveness is tracked in `.kxai/metrics.jsonl`:

```json
{"ts":"...","family":"git","before":5000,"after":1200,"saved_pct":76}
```

`is_stage_worthwhile(family, threshold?)` queries this before running heavy stages. Returns neutral (1.0) if insufficient data.

## Directory Layout

```
apps/tui/src/compaction/
  ├── mod.rs              # PipelineOrchestrator, CompressionContext, PipelineConfig
  ├── router.rs           # ContentRouter: type detection → pipeline selection
  ├── precall.rs          # Pre-call command rewriting + file blocking
  ├── safety.rs           # Secrets redaction, binary detection, oversized guard
  ├── reformat.rs         # Lossless reformat transforms
  ├── offload.rs          # Offload transforms: diff fold, log fold, family filters
  ├── crusher.rs          # SmartCrusher: JSON array compression
  ├── skeleton.rs         # AST skeleton extraction
  ├── dedup.rs            # Cross-call deduplication
  ├── progressive.rs      # Progressive disclosure + auto-escalation
  ├── algorithms.rs       # LTSC + LZW compression
  ├── auto_tune.rs        # Per-family metrics tracking
  ├── ccr.rs              # CCR store: put/get by BLAKE3 hash
  └── conservative.rs     # Conservative filter: never inflate

apps/tui/src/session.rs:  + CCR methods (put_ccr, get_ccr, save_compacted_raw)
apps/tui/src/model/chat.rs: + compact_smart() method
apps/tui/src/update/chat.rs: + /compact and /compact deep slash commands
```

## Token Reset Policy

- Token usage resets **only on compaction**, not on agent switch
- Agent switch preserves the running total
- `UpdateTokenUsage(0)` action is pushed alongside `CompactHeadDelta` in `poll_events()`

## Reversibility

All compacted context is reversible via CCR:

1. Originals saved to `.kxai/session/{uuid}/compacted/{ts}/raw.jsonl`
2. LLM calls `read_compacted_log` tool → `CcrStore::get(hash)` → returns original
3. Session learnings saved to `.kxai/session/{uuid}/memory.jsonl` (same schema as global `learnings.jsonl`)

## Related

- [Conversational Agent](../agents/conversational-agent.md)
- [Session Store](../core/session-store.md)
- [Headroom Reference](https://github.com/chopratejas/headroom)
- [OpenToken Reference](https://github.com/MrGray17/opentoken)
