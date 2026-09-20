#[cfg(windows)]
use std::ffi::{OsStr, OsString};
use std::path::Path;
#[cfg(windows)]
use std::path::{Component, PathBuf};

use portable_pty::CommandBuilder;

#[cfg(not(windows))]
pub(super) fn build_shell_command(_cwd: &Path) -> anyhow::Result<CommandBuilder> {
    Ok(CommandBuilder::new_default_prog())
}

#[cfg(windows)]
pub(super) fn build_shell_command(_cwd: &Path) -> anyhow::Result<CommandBuilder> {
    let spec = ShellSpec::resolve()?;
    let mut cmd = CommandBuilder::new(spec.program.as_os_str());
    cmd.args(spec.args);
    Ok(cmd)
}

#[cfg(windows)]
#[derive(Debug, Eq, PartialEq)]
struct ShellSpec {
    program: PathBuf,
    args: Vec<OsString>,
}

#[cfg(windows)]
impl ShellSpec {
    fn resolve() -> anyhow::Result<Self> {
        resolve_windows_shell(&WindowsShellEnv::from_process(), &Path::is_file)
    }

    fn new(program: PathBuf) -> Self {
        let args = shell_args_for(&program);
        Self { program, args }
    }
}

#[cfg(windows)]
#[derive(Clone, Debug, Default)]
struct WindowsShellEnv {
    tui_shell: Option<OsString>,
    path: Option<OsString>,
    pathext: Option<OsString>,
    comspec: Option<OsString>,
    system_root: Option<OsString>,
}

#[cfg(windows)]
impl WindowsShellEnv {
    fn from_process() -> Self {
        Self {
            tui_shell: std::env::var_os("KOTELI_TUI_SHELL"),
            path: std::env::var_os("PATH"),
            pathext: std::env::var_os("PATHEXT"),
            comspec: std::env::var_os("ComSpec"),
            system_root: std::env::var_os("SystemRoot"),
        }
    }
}

#[cfg(windows)]
fn resolve_windows_shell(
    env: &WindowsShellEnv,
    is_file: &impl Fn(&Path) -> bool,
) -> anyhow::Result<ShellSpec> {
    if let Some(program) = env.tui_shell.as_deref() {
        if let Some(program) = resolve_executable(program, env, is_file) {
            return Ok(ShellSpec::new(program));
        }

        anyhow::bail!(
            "KOTELI_TUI_SHELL is set to '{}' but it could not be resolved as an executable; set it to an executable path/name, not a full command line, or unset it to use the default shell",
            program.to_string_lossy()
        );
    }

    for program in [OsStr::new("pwsh.exe"), OsStr::new("powershell.exe")] {
        if let Some(program) = resolve_executable(program, env, is_file) {
            return Ok(ShellSpec::new(program));
        }
    }

    if let Some(program) = env.comspec.as_deref()
        && let Some(program) = resolve_executable(program, env, is_file)
    {
        return Ok(ShellSpec::new(program));
    }

    if let Some(program) = resolve_executable(OsStr::new("cmd.exe"), env, is_file) {
        return Ok(ShellSpec::new(program));
    }

    anyhow::bail!(
        "failed to resolve a Windows shell; tried pwsh.exe, powershell.exe, ComSpec, and cmd.exe"
    )
}

#[cfg(windows)]
fn resolve_executable(
    program: &OsStr,
    env: &WindowsShellEnv,
    is_file: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }

    let program = PathBuf::from(program);
    if is_bare_program(&program) {
        for dir in search_dirs_for(&program, env) {
            let candidate = dir.join(&program);
            if let Some(path) = first_existing_executable_variant(&candidate, env, is_file) {
                return Some(path);
            }
        }
        return None;
    }

    first_existing_executable_variant(&program, env, is_file)
}

#[cfg(windows)]
fn first_existing_executable_variant(
    program: &Path,
    env: &WindowsShellEnv,
    is_file: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    executable_variants(program, env)
        .into_iter()
        .find(|path| is_file(path))
}

#[cfg(windows)]
fn executable_variants(program: &Path, env: &WindowsShellEnv) -> Vec<PathBuf> {
    if program.extension().is_some() {
        return vec![program.to_path_buf()];
    }

    let mut variants = vec![program.to_path_buf()];
    variants.extend(pathexts(env).into_iter().map(|extension| {
        let mut path = program.to_path_buf();
        path.set_extension(extension);
        path
    }));
    variants
}

#[cfg(windows)]
fn pathexts(env: &WindowsShellEnv) -> Vec<OsString> {
    let raw = env
        .pathext
        .as_deref()
        .unwrap_or_else(|| OsStr::new(".COM;.EXE;.BAT;.CMD"));
    raw.to_string_lossy()
        .split(';')
        .filter_map(|extension| {
            let extension = extension.trim().trim_start_matches('.');
            (!extension.is_empty()).then(|| OsString::from(extension))
        })
        .collect()
}

#[cfg(windows)]
fn search_dirs_for(program: &Path, env: &WindowsShellEnv) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env
        .path
        .as_deref()
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();

    if is_builtin_windows_shell(program)
        && let Some(system_root) = env.system_root.as_deref()
        && !system_root.is_empty()
    {
        dirs.push(PathBuf::from(system_root).join("System32"));
    }

    dirs
}

#[cfg(windows)]
fn is_bare_program(program: &Path) -> bool {
    program
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
        && program.components().count() == 1
}

#[cfg(windows)]
fn is_builtin_windows_shell(program: &Path) -> bool {
    let Some(name) = program.file_name() else {
        return false;
    };
    let name = name.to_string_lossy();
    name.eq_ignore_ascii_case("cmd")
        || name.eq_ignore_ascii_case("cmd.exe")
        || name.eq_ignore_ascii_case("powershell")
        || name.eq_ignore_ascii_case("powershell.exe")
}

#[cfg(windows)]
fn shell_args_for(program: &Path) -> Vec<OsString> {
    let Some(name) = program.file_name() else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    if name.eq_ignore_ascii_case("pwsh")
        || name.eq_ignore_ascii_case("pwsh.exe")
        || name.eq_ignore_ascii_case("powershell")
        || name.eq_ignore_ascii_case("powershell.exe")
    {
        vec![OsString::from("-NoLogo")]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::*;
    #[cfg(windows)]
    use std::collections::HashSet;
    #[cfg(windows)]
    fn env_for_test() -> WindowsShellEnv {
        WindowsShellEnv {
            path: Some(OsString::from(r"C:\bin;C:\Windows\System32")),
            pathext: Some(OsString::from(".EXE;.CMD")),
            system_root: Some(OsString::from(r"C:\Windows")),
            ..Default::default()
        }
    }

    #[cfg(windows)]
    fn existing(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let paths: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |path| paths.contains(path)
    }

    #[cfg(windows)]
    #[test]
    fn koteli_shell_wins_when_valid() {
        let mut env = env_for_test();
        env.tui_shell = Some(OsString::from("custom.exe"));
        let spec =
            resolve_windows_shell(&env, &existing(&[r"C:\bin\custom.exe", r"C:\bin\pwsh.exe"]))
                .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\custom.exe"));
        assert!(spec.args.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn invalid_koteli_shell_returns_error() {
        let mut env = env_for_test();
        env.tui_shell = Some(OsString::from("pwsh.exe -NoLogo"));
        let err = resolve_windows_shell(&env, &existing(&[r"C:\bin\pwsh.exe"]))
            .expect_err("invalid override should not fall back");

        assert!(err.to_string().contains("KOTELI_TUI_SHELL"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_fallback_prefers_pwsh_then_powershell() {
        let env = env_for_test();
        let spec = resolve_windows_shell(
            &env,
            &existing(&[
                r"C:\bin\pwsh.exe",
                r"C:\bin\powershell.exe",
                r"C:\Windows\System32\cmd.exe",
            ]),
        )
        .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\pwsh.exe"));
        assert_eq!(spec.args, vec![OsString::from("-NoLogo")]);

        let spec = resolve_windows_shell(
            &env,
            &existing(&[r"C:\bin\powershell.exe", r"C:\Windows\System32\cmd.exe"]),
        )
        .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\powershell.exe"));
        assert_eq!(spec.args, vec![OsString::from("-NoLogo")]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_fallback_uses_comspec_then_cmd() {
        let mut env = env_for_test();
        env.comspec = Some(OsString::from(r"C:\tools\cmd.exe"));
        let spec = resolve_windows_shell(
            &env,
            &existing(&[r"C:\tools\cmd.exe", r"C:\Windows\System32\cmd.exe"]),
        )
        .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\tools\cmd.exe"));
        assert!(spec.args.is_empty());

        env.comspec = Some(OsString::from(r"C:\missing\cmd.exe"));
        let spec =
            resolve_windows_shell(&env, &existing(&[r"C:\Windows\System32\cmd.exe"])).unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        assert!(spec.args.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn pathext_is_used_for_extensionless_candidates() {
        let mut env = env_for_test();
        env.tui_shell = Some(OsString::from("custom"));
        let spec = resolve_windows_shell(&env, &existing(&[r"C:\bin\custom.EXE"])).unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\custom.EXE"));
        assert!(spec.args.is_empty());
    }
}
