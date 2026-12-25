//! The commands the host shell never runs, told by what they would destroy.
//!
//! WHY the target, not the text: a check for the text `rm -rf /` also refused
//! `rm -rf /tmp/x`, and each refusal cost the model another call (T-478).
//!
//! It is a guard against a slip, not a boundary: it reads the command's words
//! about as a shell cuts them, and cannot know what a script, a variable, or
//! another program does. The confirmation before a command and
//! `[agent_shell].mode = "oci"` are what confine one
//! (`docs/core/security-model.md`).

use std::path::{Component, Path, PathBuf};

const RECURSIVE_RM: &str = "rm -rf of /, of a directory directly under it, or of one that holds the home or project directory";
const MKFS: &str = "mkfs";
const ENDLESS_DD: &str = "dd if=/dev/zero onto a device or without count=";

/// What `command` is refused for, or `None` when it may run.
///
/// `kept` are the directories a recursive `rm` may not take, by their own
/// path or by a parent's: the user's home and the project.
pub(super) fn refused(command: &str, kept: &[PathBuf]) -> Option<&'static str> {
    command
        .replace("\\\n", " ")
        .replace(['"', '\''], "")
        .split([';', '|', '&', '\n', '`', '(', ')'])
        .find_map(|part| {
            let words: Vec<&str> = part
                .split_whitespace()
                .map(|word| word.trim_start_matches('\\'))
                .collect();
            // WHY every word, not the first: `sudo`, `env`, `xargs`, and
            // `sh -c "…"` name the program they run after their own.
            (0..words.len()).find_map(|at| refused_at(&words, at, kept))
        })
}

/// What the program at `words[at]` is refused for, given the words after it.
fn refused_at(words: &[&str], at: usize, kept: &[PathBuf]) -> Option<&'static str> {
    let program = words[at].rsplit('/').next().unwrap_or_default();
    let arguments = &words[at + 1..];
    match program {
        "rm" => {
            let recursive = arguments.iter().any(|word| match word.strip_prefix("--") {
                Some(long) => !long.is_empty() && "recursive".starts_with(long),
                None => word.starts_with('-') && word.contains(['r', 'R']),
            });
            let taken = arguments.iter().any(|word| takes_kept(word, kept));
            (recursive && taken).then_some(RECURSIVE_RM)
        }
        "dd" => {
            let zero = arguments.contains(&"if=/dev/zero");
            let counted = arguments.iter().any(|word| word.starts_with("count="));
            let device = arguments
                .iter()
                .any(|word| word.starts_with("of=/dev/") && *word != "of=/dev/null");
            (zero && (device || !counted)).then_some(ENDLESS_DD)
        }
        _ if program == "mkfs" || program.starts_with("mkfs.") => {
            // WHY not wherever it is named: `grep mkfs notes.md` runs none.
            let runs = at == 0 || arguments.iter().any(|word| word.starts_with(['$', '/']));
            runs.then_some(MKFS)
        }
        _ => None,
    }
}

/// Whether `word` names `/`, a directory directly under it, or one that is or
/// holds a `kept` one; the entries of a directory (`/usr/*`) count as it.
fn takes_kept(word: &str, kept: &[PathBuf]) -> bool {
    let path = word.split(['<', '>']).next().unwrap_or_default();
    // WHY not `$HOME` or `~`: a command that sets HOME to a scratch folder
    // and clears it is harmless, and one of a real turn did.
    if !path.starts_with('/') {
        return false;
    }

    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    if parts
        .last()
        .is_some_and(|last| last.chars().all(|c| "*.?[]{},!".contains(c)))
    {
        parts.pop();
    }
    parts.len() <= 1 || kept.iter().any(|kept| holds(&parts, kept))
}

/// Whether the directory `parts` names is `kept` or one of its parents; a
/// part the shell fills in (`k*`, `$USER`) may name any.
fn holds(parts: &[&str], kept: &Path) -> bool {
    let kept: Vec<_> = kept
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    parts.len() <= kept.len()
        && parts
            .iter()
            .zip(&kept)
            .all(|(part, name)| part.contains(['*', '?', '[', '{', '$']) || *part == name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused_with_home(command: &str) -> Option<&'static str> {
        let kept = ["/home/ada", "/home/ada/src/shop"].map(PathBuf::from);
        refused(command, &kept)
    }

    #[test]
    fn a_command_that_takes_a_whole_system_or_home_is_refused() {
        for command in [
            "rm -rf /",
            "rm -rf /*",
            "rm -rf /.",
            "rm -rf //",
            "rm -rf \"/\"",
            "rm -rf /tmp/x /",
            "rm -rf /tmp/x/../..",
            "rm -rf /usr",
            "rm -rf /usr/",
            "rm -rf /usr/*",
            "rm -rf /etc 2>/dev/null",
            "rm -rf /etc>/dev/null",
            "rm -rf /$DIR",
            "rm -rf /home/ada",
            "rm -rf /home/ada/*",
            "rm -rf /home/ada/.*",
            "rm -rf /home/a*",
            "rm -rf /home/$USER",
            "rm -rf /home/ada/src",
            "rm -rf /home/ada/src/shop",
            "rm -fr /",
            "rm -r -f /",
            "rm -R /usr",
            "rm --recursive --force /",
            "rm -rf --no-preserve-root /",
            "rm / -rf",
            "rm -rf \\\n  /",
            "/bin/rm -rf /",
            "\\rm -rf /",
            "sudo rm -rf /",
            "cd /tmp && rm -rf /",
            "echo x; rm -rf /; echo y",
            "bash -c \"rm -rf /\"",
            "echo $(rm -rf /)",
            "find . -name x | xargs rm -rf /",
        ] {
            assert_eq!(refused_with_home(command), Some(RECURSIVE_RM), "{command}");
        }
    }

    /// The first group are commands of real turns, refused before T-478.
    #[test]
    fn a_command_that_takes_one_folder_or_file_runs() {
        for command in [
            "rm -rf /tmp/qoltest",
            "rm -rf /tmp/qoltest/",
            "rm -rf /tmp/qoltest /tmp/qolout && mkdir -p /tmp/qoltest",
            "cd /tmp/x && rm -rf /tmp/x/repo/.git/objects 2>/dev/null; ls /",
            "rm -rf /home/ada/src/shop/bin/__pycache__",
            "rm -rf /tmp/origin.git\ncd /",
            "rm -rf /home/ada/src/shop/target/*",
            "rm -rf /home/ada/src/other",
            "rm -rf /home/bob",
            "rm -rf /tmp/$NAME",
            "rm -rf /tmp/{a,b}",
            "export HOME=/tmp/scratch; rm -rf \"$HOME\"; mkdir -p \"$HOME\"",
            "rm -rf target",
            "rm -rf ./build ../other",
            "rm /tmp/x",
            "rm -f /vmlinuz.old",
            "ls -r /",
        ] {
            assert_eq!(refused_with_home(command), None, "{command}");
        }
    }

    #[test]
    fn dd_is_refused_onto_a_device_or_without_an_end() {
        for command in [
            "dd if=/dev/zero of=/dev/sda",
            "dd if=/dev/zero of=/dev/sda bs=1M count=1",
            "dd of=/dev/sda count=1 if=/dev/zero",
            "dd if=/dev/zero of=big.bin",
            "sudo dd if=/dev/zero of=big.bin bs=1M",
        ] {
            assert_eq!(refused_with_home(command), Some(ENDLESS_DD), "{command}");
        }
        for command in [
            "dd if=/dev/zero of=bigfile bs=1M count=2 2>/dev/null",
            "dd if=/dev/zero of=$T/big/small bs=1k count=1 2>/dev/null",
            "dd if=/dev/zero of=/tmp/x/big.bin bs=1M count=5",
            "dd if=/dev/zero of=/dev/null bs=1M count=5",
            "dd if=in.bin of=out.bin",
        ] {
            assert_eq!(refused_with_home(command), None, "{command}");
        }
    }

    #[test]
    fn mkfs_is_refused_where_it_runs_not_where_it_is_named() {
        for command in [
            "mkfs /dev/null",
            "mkfs.ext4 /dev/sdb1",
            "mkfs.ext4 disk.img",
            "/sbin/mkfs.ext4 -F /dev/sdb1",
            "sudo mkfs.ext4 $DISK",
            "echo x; mkfs /dev/null",
        ] {
            assert_eq!(refused_with_home(command), Some(MKFS), "{command}");
        }
        for command in ["grep -rn mkfs docs", "man mkfs.ext4", "which mkfs"] {
            assert_eq!(refused_with_home(command), None, "{command}");
        }
    }
}
