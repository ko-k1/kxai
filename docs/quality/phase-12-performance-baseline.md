---
title: Phase 0/12 performance and release evidence
tags: [performance, baseline, benchmark, release, evidence]
related: [testing-strategy.md, ../generated/crate-dependencies.md]
priority: required
reading_order: 8
---

# Phase 0/12 performance and release evidence

Status: **Current — 0.1.0 compatibility-release evidence** as of 2026-07-26,
measured that day against baseline commit
`fb0b4738b914d0acf8aa97910e83a906630371c7`.

The machine-readable values are in
[`../generated/phase-0-12-performance-evidence.json`](../generated/phase-0-12-performance-evidence.json).
The baseline-only manifest adapter is preserved in
[`../generated/phase-0-baseline-harness.patch`](../generated/phase-0-baseline-harness.patch).

## Environment

- Windows NT `10.0.26200.0`, AMD64;
- AMD Ryzen 7 5700X, 8 physical / 16 logical cores;
- 137,359,908,864 bytes physical RAM;
- PowerShell `5.1.26100.7705`, Tokyo Standard Time;
- `rustc 1.97.1 (8bab26f4f 2026-07-14)`;
- Cargo `1.97.1 (c980f4866 2026-06-30)`;
- LLVM 22.1.6;
- Criterion 0.5.1;
- `cargo-llvm-cov` 0.8.7.

Criterion used 30 samples, a one-second warm-up, and a three-second requested
measurement window. Filesystem cases extended the window when required to
collect 30 samples. Plotters was used because Gnuplot was unavailable.

## Reproduction

Create the baseline beside the current checkout so the preserved adapter can
refer to the release benchmark sources:

```powershell
# Run from the repository root; <repo> below is that checkout's path.
git worktree add ..\koteli-phase0-baseline fb0b4738b914d0acf8aa97910e83a906630371c7
Set-Location ..\koteli-phase0-baseline
git apply <repo>\docs\generated\phase-0-baseline-harness.patch
cargo generate-lockfile
```

Use one Criterion target directory for the paired samples:

```powershell
$env:CARGO_TARGET_DIR = '<repo>\target\phase0-comparison'

Set-Location <repo>\..\koteli-phase0-baseline
cargo bench -p koteli-core --bench phase0 -- --noplot --save-baseline before
cargo bench -p koteli-protocol --bench phase0 -- --noplot --save-baseline before
cargo bench -p koteli-infrastructure --bench phase0 -- --noplot --save-baseline before
cargo bench -p koteli --bench phase0 --features phase0-bench,phase0-baseline -- --noplot --save-baseline before

Set-Location <repo>
cargo bench -p koteli-core --bench phase0 -- --noplot --baseline before
cargo bench -p koteli-protocol --bench phase0 -- --noplot --baseline before
cargo bench -p koteli-infrastructure --bench phase0 -- --noplot --baseline before
cargo bench -p koteli --bench phase0 --features phase0-bench -- --noplot --baseline before
```

The reported point estimates came from warmed, immediately paired runs on the
same host. Cold first-run values were discarded. Markdown rendering and local
summary timings changed direction between nearby runs despite
behavior-equivalent source apart from relocation/import changes; they are
reported, but are not treated as reliable regressions or improvements.

## Criterion comparison

| Scenario | Baseline | 0.1.0 | Change | Decision |
|---|---:|---:|---:|---|
| scheduler select, 1,000 ready | 187.60 µs | 160.20 µs | -14.6% | no regression |
| event publish, no subscriber | 14.437 µs | 15.031 µs | +4.1% | within envelope |
| protocol request encode | 1.2399 µs | 1.2174 µs | -1.8% | no regression |
| protocol request decode | 2.2206 µs | 2.1055 µs | -5.2% | no regression |
| protocol response encode | 525.55 ns | 517.77 ns | -1.5% | no regression |
| protocol response decode | 886.01 ns | 889.59 ns | +0.4% | within envelope |
| repository snapshot, 64 files | 50.139 ms | 53.947 ms | +7.6% | within envelope |
| repository commit, one file | 51.300 ms | 52.438 ms | +2.2% | within envelope |
| repository rollback, one file | 26.398 ms | 27.316 ms | +3.5% | within envelope |
| Markdown render/wrap | 375.32 µs | 266.44 µs | -29.0% | host-frequency sensitive |
| compaction estimate/split | 44.303 µs | 16.347 µs | -63.1% | improved |
| local compaction summary | 688.00 µs | 528.24 µs | -23.2% | host-frequency sensitive |
| session load, 64 messages | 177.69 µs | 286.92 µs | +61.5% | accepted safety cost |
| session append transaction | 2.9961 ms | 12.198 ms | +307.1% | accepted safety cost |
| session compaction transaction | 5.8469 ms | 14.789 ms | +152.9% | accepted safety cost |

The three session regressions exceed the 10% investigation threshold and are
accepted for this compatibility release. They pay for versioned and validated
message envelopes, multi-file transactional replacement, durable
roll-forward metadata and filesystem synchronization, and preservation of the
raw compaction archive. Removing those operations would restore the unsafe
partial-write and history-loss behavior that Phase 10 was required to remove.
The persistence tests cover recovery and compatibility; future optimization
may batch or reduce synchronization only if it preserves those contracts.

The compaction split improvement comes from computing suffix token totals once
instead of repeatedly summing suffixes. This is an implementation
optimization with unchanged split semantics and is covered by the existing
four compaction tests.

## Release binary sizes

Both commits used the same release profile: stripped binaries, `opt-level =
"z"`, LTO, one codegen unit, and abort-on-panic.

```powershell
cargo build --release --workspace
```

| Executable | Baseline bytes | 0.1.0 bytes | Change |
|---|---:|---:|---:|
| `koteli-cli.exe` | 5,265,920 | 5,344,256 | +1.49% |
| `kotelid.exe` | 5,223,424 | 5,225,984 | +0.05% |
| `koteli.exe` | 3,930,112 | 4,015,616 | +2.18% |
| `koteli-gui.exe` | 4,929,536 | 4,944,384 | +0.30% |

No binary increased by 10%.

## Retained process memory

[`../../scripts/measure_daemon_memory.ps1`](../../scripts/measure_daemon_memory.ps1)
starts the exact supplied daemon path, sends 200 status requests and opens then
disconnects 50 SSE subscriptions, samples ten times before and after, and
verifies the process path before stopping the spawned PID.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\measure_daemon_memory.ps1 `
  -Executable <build-dir-b0>\release\kotelid.exe -TcpPort <unused-port> -HttpPort <unused-port>
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\measure_daemon_memory.ps1 `
  -Executable <build-dir-b1>\release\kotelid.exe -TcpPort <unused-port> -HttpPort <unused-port>
```

| Median metric | Baseline | 0.1.0 | Change |
|---|---:|---:|---:|
| idle working set | 14,065,664 B | 14,106,624 B | +0.29% |
| retained working set | 14,204,928 B | 14,270,464 B | +0.46% |
| idle private bytes | 4,866,048 B | 4,878,336 B | +0.25% |
| retained private bytes | 5,025,792 B | 5,042,176 B | +0.33% |

The retained-memory change is below 1%. Contract tests separately enforce
bounded event journals, forwarding channels, GUI history/reasoning, terminal
replay gaps, and channel saturation/closure behavior.

## Package and source counts

| Metric | Baseline | 0.1.0 |
|---|---:|---:|
| workspace packages | 11 | 12 |
| Rust files | 236 | 248 |
| Rust lines | 65,121 | 68,917 |

The added package is the non-publishable, production-disconnected
`koteli-semantic` quarantine. Source growth includes the protocol/application
ownership split, safety code, compatibility fixtures, and tests; it is not a
new product feature.

## Coverage

The same `cargo-llvm-cov` 0.8.7 binary was used for both trees:

```powershell
target\tools\bin\cargo-llvm-cov.exe llvm-cov --workspace --json `
  --summary-only --output-path target\coverage-current.json
```

| Coverage | Baseline | 0.1.0 | Change |
|---|---:|---:|---:|
| lines | 65.9703% (27,978 / 42,410) | 72.7537% (31,773 / 43,672) | +6.7834 pp |
| functions | 67.6444% (2,952 / 4,364) | 72.9537% (3,369 / 4,618) | +5.3093 pp |
| regions | 65.1010% (41,608 / 63,913) | 72.4625% (47,047 / 64,926) | +7.3615 pp |

Branch coverage is unavailable on this Windows toolchain. Stable Rust
correctly rejects `-Z coverage-options=branch`. With nightly Rust and its
matching LLVM tools, all instrumented workspace tests passed, but
`llvm-cov.exe export` crashed with access violation `0xC0000005`. A narrowed
`koteli-core` run also passed all 53 tests and reproduced the same exporter
crash:

```powershell
rustup run nightly target\tools\bin\cargo-llvm-cov.exe llvm-cov `
  --package koteli-core --branch --json --summary-only `
  --output-path target\coverage-branch-core.json
```

The exporter failure means there is no defensible branch percentage for this
Windows release. It does not turn the tool's empty branch counters into 0%
coverage. Direct success/failure, table-driven, migration, and property tests
remain the release gate.

## Related documents

- [Testing Strategy](testing-strategy.md)
- [Workspace crate dependencies](../generated/crate-dependencies.md)
