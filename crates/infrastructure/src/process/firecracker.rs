//! Running a check in a Firecracker microVM (I-058 S3).
//!
//! The guest is the user's: a read-only root filesystem whose init reads
//! the change from the second drive (`/dev/vdb`, a tar image), runs the
//! command given as hex on the kernel command line (`koteli.cmd=`, with
//! `koteli.env=` for its environment), prints its output between
//! `KOTELI_OUTPUT_BEGIN` and `KOTELI_OUTPUT_END`, then `KOTELI_EXIT=<code>`,
//! and powers off. This module boots it and reads that back.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where a microVM's pieces are, from `[firecracker]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirecrackerSettings {
    pub binary: PathBuf,
    pub kernel: PathBuf,
    pub rootfs: PathBuf,
    pub vcpus: u32,
    pub memory_mib: u32,
}

/// What a check printed and how it exited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestOutput {
    pub exit_code: i32,
    pub output: String,
}

/// Boots one microVM per check.
#[derive(Debug, Clone)]
pub struct FirecrackerRunner {
    settings: FirecrackerSettings,
}

const OUTPUT_BEGIN: &str = "KOTELI_OUTPUT_BEGIN";
const OUTPUT_END: &str = "KOTELI_OUTPUT_END";
const EXIT_PREFIX: &str = "KOTELI_EXIT=";

/// Each piece `settings` needs that this host lacks, named for the user;
/// `kvm` is the KVM device (`/dev/kvm`).
///
/// WHY all at once: a user setting up a microVM fixes every missing piece in
/// one go, not one per restart.
pub fn missing(settings: &FirecrackerSettings, kvm: &Path) -> Vec<String> {
    let mut missing = Vec::new();
    let binary = if settings.binary.components().count() == 1 {
        which::which(&settings.binary).ok()
    } else {
        settings.binary.is_file().then(|| settings.binary.clone())
    };
    if binary.is_none() {
        missing.push(format!(
            "the firecracker binary ({}) was not found",
            settings.binary.display()
        ));
    }
    let kvm_usable = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(kvm)
        .is_ok();
    if !kvm_usable {
        missing.push(format!(
            "{} is absent or not readable and writable (KVM)",
            kvm.display()
        ));
    }
    for (what, path) in [("kernel", &settings.kernel), ("rootfs", &settings.rootfs)] {
        if !path.is_file() {
            missing.push(format!("the {what} {} does not exist", path.display()));
        }
    }
    missing
}

impl FirecrackerRunner {
    /// A runner for `settings`, or each missing piece of this host.
    pub fn detect(settings: FirecrackerSettings, kvm: &Path) -> Result<Self, Vec<String>> {
        let missing = missing(&settings, kvm);
        if missing.is_empty() {
            Ok(Self { settings })
        } else {
            Err(missing)
        }
    }

    /// Run `command` with `env` on the files under `root` in a fresh
    /// microVM, within `timeout`.
    pub async fn run(
        &self,
        root: &Path,
        command: &[String],
        env: &[(String, String)],
        timeout: Duration,
    ) -> Result<GuestOutput, String> {
        let scratch =
            tempfile::tempdir().map_err(|error| format!("a scratch directory: {error}"))?;
        let image = scratch.path().join("change.tar");
        let root_owned = root.to_path_buf();
        let image_owned = image.clone();
        tokio::task::spawn_blocking(move || write_tar(&root_owned, &image_owned))
            .await
            .map_err(|error| format!("packing the change: {error}"))?
            .map_err(|error| format!("packing the change: {error}"))?;
        let config = scratch.path().join("config.json");
        std::fs::write(&config, self.config(&image, command, env).to_string())
            .map_err(|error| format!("writing the microVM config: {error}"))?;
        let mut process = tokio::process::Command::new(&self.settings.binary);
        process
            .arg("--no-api")
            .arg("--config-file")
            .arg(&config)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let output = tokio::time::timeout(timeout, process.output())
            .await
            .map_err(|_| format!("the microVM did not finish within {}s", timeout.as_secs()))?
            .map_err(|error| format!("starting firecracker: {error}"))?;
        read_serial(&String::from_utf8_lossy(&output.stdout))
    }

    /// The Firecracker config that boots `image` with `command`.
    fn config(
        &self,
        image: &Path,
        command: &[String],
        env: &[(String, String)],
    ) -> serde_json::Value {
        let hex =
            |text: String| -> String { text.bytes().map(|byte| format!("{byte:02x}")).collect() };
        let command = hex(serde_json::to_string(command).unwrap_or_default());
        let env = hex(serde_json::to_string(env).unwrap_or_default());
        serde_json::json!({
            "boot-source": {
                "kernel_image_path": self.settings.kernel,
                "boot_args": format!("console=ttyS0 reboot=k panic=1 koteli.cmd={command} koteli.env={env}"),
            },
            "drives": [
                {"drive_id": "rootfs", "path_on_host": self.settings.rootfs, "is_root_device": true, "is_read_only": true},
                {"drive_id": "change", "path_on_host": image, "is_root_device": false, "is_read_only": true},
            ],
            "machine-config": {"vcpu_count": self.settings.vcpus, "mem_size_mib": self.settings.memory_mib},
        })
    }
}

/// The command's output and exit code from the guest's serial `log`.
fn read_serial(log: &str) -> Result<GuestOutput, String> {
    let exit = log
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(EXIT_PREFIX)?.parse::<i32>().ok());
    let Some(exit_code) = exit else {
        let tail: Vec<&str> = log
            .lines()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!(
            "the microVM ended without the check's exit code (KOTELI_EXIT=); its last lines: {}",
            if tail.is_empty() {
                "(none)".to_owned()
            } else {
                tail.join(" | ")
            }
        ));
    };
    let output = match (log.find(OUTPUT_BEGIN), log.rfind(OUTPUT_END)) {
        (Some(begin), Some(end)) if begin < end => {
            log[begin + OUTPUT_BEGIN.len()..end].trim().to_owned()
        }
        _ => String::new(),
    };
    Ok(GuestOutput { exit_code, output })
}

/// Write every file under `root` (but `target/` and `.git/`) to a ustar
/// archive at `path`.
///
/// WHY by hand: a ustar writer is a few headers, and it spares a crate or
/// the host's `tar` for one image per check.
fn write_tar(root: &Path, path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if relative == "target" || relative == ".git" {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let data = std::fs::read(&path)?;
                out.write_all(&ustar_header(&relative, data.len() as u64)?)?;
                out.write_all(&data)?;
                out.write_all(&vec![0u8; (512 - data.len() % 512) % 512])?;
            }
        }
    }
    out.write_all(&[0u8; 1024])?;
    out.flush()
}

/// A ustar header for a regular file `name` of `size` bytes.
fn ustar_header(name: &str, size: u64) -> std::io::Result<[u8; 512]> {
    let mut header = [0u8; 512];
    let (prefix, name) = if name.len() <= 100 {
        ("", name)
    } else {
        let split = name[..name.len().min(155)]
            .rfind('/')
            .filter(|at| name.len() - at - 1 <= 100)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{name}: too long for a tar name"),
                )
            })?;
        (&name[..split], &name[split + 1..])
    };
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    header[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    header[136..147].copy_from_slice(b"00000000000");
    header[156] = b'0';
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    header[148..156].copy_from_slice(b"        ");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    Ok(header)
}

#[cfg(test)]
mod tests;
