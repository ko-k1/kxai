use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use koteli_protocol::{RequestEnvelope, ResponseEnvelope};
use serde_json::json;

fn protocol_codec(c: &mut Criterion) {
    let request = RequestEnvelope::new(
        42,
        "task_submit",
        json!({
            "description": "refactor package boundaries",
            "kind": "coding",
            "priority": 64,
            "context_refs": ["docs/architecture/project-structure.md"],
            "metadata": {
                "agent": "Build",
                "model": "mock",
                "labels": ["phase0", "compatibility"]
            }
        }),
    );
    let encoded = serde_json::to_vec(&request).expect("encode benchmark request");

    let mut group = c.benchmark_group("protocol");
    group.throughput(Throughput::Bytes(encoded.len() as u64));
    group.bench_function("encode_request", |bencher| {
        bencher.iter(|| {
            criterion::black_box(
                serde_json::to_vec(criterion::black_box(&request))
                    .expect("request encoding should succeed"),
            );
        });
    });
    group.bench_function("decode_request", |bencher| {
        bencher.iter(|| {
            criterion::black_box(
                serde_json::from_slice::<RequestEnvelope>(criterion::black_box(&encoded))
                    .expect("request decoding should succeed"),
            );
        });
    });

    let response = ResponseEnvelope::ok(
        42,
        json!({
            "task_id": "018f0000-0000-7000-8000-000000000001",
            "state": "queued",
            "accepted": true
        }),
    );
    let response_bytes = serde_json::to_vec(&response).expect("encode benchmark response");
    group.throughput(Throughput::Bytes(response_bytes.len() as u64));
    group.bench_function("encode_response", |bencher| {
        bencher.iter(|| {
            criterion::black_box(
                serde_json::to_vec(criterion::black_box(&response))
                    .expect("response encoding should succeed"),
            );
        });
    });
    group.bench_function("decode_response", |bencher| {
        bencher.iter(|| {
            criterion::black_box(
                serde_json::from_slice::<ResponseEnvelope>(criterion::black_box(&response_bytes))
                    .expect("response decoding should succeed"),
            );
        });
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(std::time::Duration::from_secs(1))
        .measurement_time(std::time::Duration::from_secs(3));
    targets = protocol_codec
}
criterion_main!(benches);
