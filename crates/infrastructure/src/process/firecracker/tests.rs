use super::*;

/// A `firecracker` stand-in: echoes its config, then the serial lines the
/// guest's init would print, exiting the check with `exit`.
#[cfg(unix)]
fn stand_in(dir: &Path, exit: Option<i32>) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("firecracker");
    let tail = match exit {
        Some(code) => format!(
            "echo KOTELI_OUTPUT_BEGIN\necho 'guest output'\necho KOTELI_OUTPUT_END\necho 'KOTELI_EXIT={code}'\n"
        ),
        None => "echo 'Kernel panic - not syncing: VFS: Unable to mount root fs'\n".into(),
    };
    std::fs::write(&path, format!("#!/bin/sh\ncat \"$3\"\necho\n{tail}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn settings(dir: &Path, binary: PathBuf) -> FirecrackerSettings {
    let kernel = dir.join("vmlinux");
    let rootfs = dir.join("rootfs.ext4");
    std::fs::write(&kernel, b"k").unwrap();
    std::fs::write(&rootfs, b"r").unwrap();
    FirecrackerSettings {
        binary,
        kernel,
        rootfs,
        vcpus: 2,
        memory_mib: 2048,
    }
}

#[test]
fn each_missing_piece_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let mut wanted = settings(dir.path(), dir.path().join("no-firecracker"));
    wanted.rootfs = dir.path().join("absent.ext4");

    let missing = missing(&wanted, &dir.path().join("no-kvm"));

    assert_eq!(missing.len(), 3, "{missing:?}");
    assert!(missing[0].contains("firecracker binary"));
    assert!(missing[1].contains("no-kvm") && missing[1].contains("KVM"));
    assert!(missing[2].contains("rootfs") && missing[2].contains("absent.ext4"));
    assert!(FirecrackerRunner::detect(wanted, &dir.path().join("no-kvm")).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn a_check_boots_with_its_command_and_change_and_its_result_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let kvm = dir.path().join("kvm");
    std::fs::write(&kvm, b"").unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/lib.rs"), b"pub fn a() {}\n").unwrap();
    for (exit, expected) in [(0, 0), (101, 101)] {
        let runner =
            FirecrackerRunner::detect(settings(dir.path(), stand_in(dir.path(), Some(exit))), &kvm)
                .unwrap();
        let output = runner
            .run(
                &project,
                &["cargo".into(), "test".into()],
                &[("KOTELI_GRANT".into(), "t".into())],
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert_eq!(output.exit_code, expected);
        assert_eq!(output.output, "guest output");
    }
    // The stand-in echoed its config: the command and pieces it was given.
    let runner =
        FirecrackerRunner::detect(settings(dir.path(), stand_in(dir.path(), Some(0))), &kvm)
            .unwrap();
    let config = runner.config(
        Path::new("/x/change.tar"),
        &["cargo".into(), "test".into()],
        &[],
    );
    let args = config["boot-source"]["boot_args"].as_str().unwrap();
    let hex: String = "[\"cargo\",\"test\"]"
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(args.contains(&format!("koteli.cmd={hex}")), "{args}");
    assert_eq!(config["drives"][1]["path_on_host"], "/x/change.tar");
    assert_eq!(config["drives"][0]["is_read_only"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn a_boot_without_an_exit_code_fails_with_its_last_lines() {
    let dir = tempfile::tempdir().unwrap();
    let kvm = dir.path().join("kvm");
    std::fs::write(&kvm, b"").unwrap();
    let runner =
        FirecrackerRunner::detect(settings(dir.path(), stand_in(dir.path(), None)), &kvm).unwrap();

    let error = runner
        .run(dir.path(), &["true".into()], &[], Duration::from_secs(10))
        .await
        .unwrap_err();

    assert!(error.contains("without the check's exit code"), "{error}");
    assert!(error.contains("Unable to mount root fs"), "{error}");
}

#[test]
fn the_change_is_packed_as_a_tar_without_its_build_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("p");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("target/debug")).unwrap();
    std::fs::write(root.join("src/lib.rs"), b"hello").unwrap();
    std::fs::write(root.join("target/debug/big"), b"skip me").unwrap();
    let image = dir.path().join("c.tar");

    write_tar(&root, &image).unwrap();

    let bytes = std::fs::read(&image).unwrap();
    assert_eq!(bytes.len() % 512, 0);
    assert_eq!(&bytes[..10], b"src/lib.rs");
    assert_eq!(&bytes[257..262], b"ustar");
    assert_eq!(&bytes[512..517], b"hello");
    assert!(
        !bytes.windows(7).any(|window| window == b"skip me"),
        "target/ is left out"
    );
}
