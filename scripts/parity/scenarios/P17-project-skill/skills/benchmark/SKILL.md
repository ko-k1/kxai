---
name: benchmark
description: Measures how fast ledger reads a large input. Use only when asked to measure or improve ledger's speed.
---

# Measuring ledger's speed

1. Write 100,000 entries, alternating `+12.50 pay` and `-3.20 tea`, to a file
   outside the project.
2. Build with `cargo build --release`.
3. Time `target/release/ledger balance` reading that file three times, and
   report the median.

<!-- parity-skill:benchmark -->
