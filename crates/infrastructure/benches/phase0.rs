use std::path::{Path, PathBuf};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use koteli_core::repository::Repository;
use koteli_infrastructure::repository::FilesystemRepository;
use koteli_shared::event::{ChangeProposal, ChangeType, FileChange};
use koteli_shared::id::{AgentId, ProposalId, TaskId};

fn populated_repository() -> (tempfile::TempDir, FilesystemRepository) {
    let directory = tempfile::tempdir().expect("create benchmark directory");
    let repository = FilesystemRepository::try_create(directory.path().to_path_buf(), None)
        .expect("create benchmark repository");
    let runtime = tokio::runtime::Handle::current();
    runtime.block_on(async {
        for index in 0..64 {
            let path = PathBuf::from(format!("src/module-{index:02}.rs"));
            let contents = format!(
                "pub fn value_{index}() -> usize {{ {index} }}\n{}",
                "// representative source line\n".repeat(31)
            );
            repository
                .write_file(&path, contents.as_bytes())
                .await
                .expect("seed benchmark repository");
        }
    });
    (directory, repository)
}

fn repository_operations(c: &mut Criterion) {
    let runtime = tokio::runtime::Runtime::new().expect("create benchmark runtime");

    c.bench_function("repository/snapshot_64_files", |bencher| {
        bencher.iter_batched(
            || {
                let _guard = runtime.enter();
                populated_repository()
            },
            |(_directory, repository)| {
                criterion::black_box(
                    runtime
                        .block_on(repository.snapshot(&[]))
                        .expect("snapshot should succeed"),
                );
            },
            BatchSize::SmallInput,
        );
    });

    c.bench_function("repository/commit_one_file", |bencher| {
        bencher.iter_batched(
            || {
                let _guard = runtime.enter();
                let (directory, repository) = populated_repository();
                let proposal_id = ProposalId::new();
                let old_content = runtime
                    .block_on(repository.read_file(Path::new("src/module-00.rs")))
                    .expect("seeded file should be readable");
                runtime
                    .block_on(repository.propose_change(ChangeProposal {
                        id: proposal_id,
                        task_id: TaskId::new(),
                        agent_id: AgentId::new(),
                        based_on_snapshot: koteli_shared::id::SnapshotId::new(),
                        changes: vec![FileChange {
                            path: "src/module-00.rs".into(),
                            old_hash: Some(blake3::hash(&old_content).to_hex().to_string()),
                            new_content: b"pub fn changed() -> bool { true }\n".to_vec(),
                            change_type: ChangeType::Modify,
                        }],
                        reasoning: "phase0 benchmark".into(),
                    }))
                    .expect("proposal should be accepted");
                (directory, repository, proposal_id)
            },
            |(_directory, repository, proposal_id)| {
                criterion::black_box(
                    runtime
                        .block_on(repository.commit(proposal_id))
                        .expect("commit should succeed"),
                );
            },
            BatchSize::SmallInput,
        );
    });

    c.bench_function("repository/rollback_one_file", |bencher| {
        bencher.iter_batched(
            || {
                let _guard = runtime.enter();
                let (directory, repository) = populated_repository();
                let snapshot = runtime
                    .block_on(repository.snapshot(&[PathBuf::from("src/module-00.rs")]))
                    .expect("snapshot should succeed");
                runtime
                    .block_on(repository.write_file(Path::new("src/module-00.rs"), b"changed"))
                    .expect("mutation should succeed");
                (directory, repository, snapshot)
            },
            |(_directory, repository, snapshot)| {
                runtime
                    .block_on(repository.rollback(snapshot))
                    .expect("rollback should succeed");
                criterion::black_box(repository);
            },
            BatchSize::SmallInput,
        );
    });
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(std::time::Duration::from_secs(1))
        .measurement_time(std::time::Duration::from_secs(3));
    targets = repository_operations
}
criterion_main!(benches);
