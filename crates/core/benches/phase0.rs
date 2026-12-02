use chrono::Utc;
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use koteli_core::event::EventBus;
use koteli_core::scheduler::Scheduler;
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;
use koteli_shared::task::{Task, TaskBudget, TaskState, ToolPermissions};

fn queued_task() -> Task {
    Task {
        id: TaskId::new(),
        description: "phase0 scheduler benchmark".into(),
        kind: "benchmark".into(),
        state: TaskState::Queued,
        priority: 64,
        dependencies: Vec::new(),
        owner: None,
        context_refs: Vec::new(),
        budget: TaskBudget::default(),
        created_at: Utc::now(),
        deadline: None,
        agent_profile: None,
        model: None,
        model_profile: None,
        tool_permissions: ToolPermissions::default(),
        retry_feedback: Vec::new(),
        brief: Default::default(),
        session: None,
        parent: None,
        resumes: None,
    }
}

fn scheduler_selection(c: &mut Criterion) {
    c.bench_function("scheduler/select_from_1000_ready", |bencher| {
        bencher.iter_batched(
            || {
                let mut scheduler = Scheduler::new(1);
                for _ in 0..1_000 {
                    scheduler
                        .enqueue(queued_task())
                        .expect("benchmark task should enqueue");
                }
                scheduler
            },
            |mut scheduler| {
                criterion::black_box(
                    scheduler
                        .schedule_next()
                        .expect("a ready task should be selected"),
                );
            },
            BatchSize::SmallInput,
        );
    });
}

fn event_publication(c: &mut Criterion) {
    let runtime = tokio::runtime::Runtime::new().expect("create benchmark runtime");
    c.bench_function("event/publish_no_subscriber", |bencher| {
        bencher.to_async(&runtime).iter_batched(
            || EventBus::with_retention(4_096),
            |bus| async move {
                bus.publish(Event::TaskCreated(TaskId::new()), None, None, None)
                    .await
                    .expect("event publication should succeed");
                criterion::black_box(bus.event_count().await);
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
    targets = scheduler_selection, event_publication
}
criterion_main!(benches);
