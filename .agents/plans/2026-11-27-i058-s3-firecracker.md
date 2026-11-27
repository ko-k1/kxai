# I-058 S3 — the Firecracker sandbox for checks (plan)

Status: done — agreed 2026-11-27; built, refusal seen live, a microVM run unverified (T-268).

Builds item 4 of the [design](../../docs/core/security-model.md#node-identity-signed-grants-and-firecracker-design-i-058), as accepted: the runner and the refusal; a real microVM run is UNVERIFIED on this host (no KVM).

## Behavior

1. **Config**: `[validation] sandbox = "firecracker"` with `[firecracker] binary` (default `firecracker` on `PATH`), `kernel`, `rootfs` (paths), `vcpus` (default 2), `memory_mib` (default 2048). Unknown keys refused.
2. **Refusal at start**: with `sandbox = "firecracker"` the daemon refuses to start, naming each missing piece: the binary not found, `/dev/kvm` absent or not read-write, the kernel or rootfs missing. It never falls back to the host (as for OCI).
3. **Runner** (`koteli-infrastructure::process::firecracker`): for each check command, pack the materialized change into a tar image (a second, read-only drive), write a Firecracker config (boot source: kernel and `console=ttyS0 reboot=k panic=1 koteli.cmd=<hex of the command>`; drives: rootfs read-only, the tar image), run `firecracker --no-api --config-file <file>` with the check's timeout, and read the serial console: the guest's init (part of the user's rootfs, its contract documented) prints the command's output between `KOTELI_OUTPUT_BEGIN`/`KOTELI_OUTPUT_END` and then `KOTELI_EXIT=<code>`. A missing exit line is a hard failure naming the boot problem (the last serial lines).
4. **Pipeline**: the validation pipeline routes cargo checks through the runner like the OCI runner; `KOTELI_GRANT` is passed in the command line's environment for the guest.

## Files

`crates/infrastructure/src/{process.rs or process/firecracker.rs, validation.rs}`; `crates/application/src/daemon/{config.rs, bootstrap.rs}`; docs (security model, configuration), `CHANGELOG.md`, trackers.

No persisted or wire change.

## Tests (each seen failing first)

Detection: each missing piece named (with temp files and a fake `/dev/kvm` path injected for tests). Runner, with a scripted `firecracker` stand-in that reads the config and prints serial lines: the config names the kernel, rootfs, the change image, and the hex command; output and exit code are read back; a passing and a failing command; a boot with no exit line fails hard with the last lines; the timeout. Config parsing. **Live**: on this host `sandbox = "firecracker"` → the daemon refuses at start with `/dev/kvm` and the binary named; a real microVM run UNVERIFIED.
