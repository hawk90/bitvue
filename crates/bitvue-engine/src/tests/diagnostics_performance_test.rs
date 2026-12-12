//! Scale tests for diagnostics stored on a stream (10,000 entries).
//!
//! These used to assert wall-clock limits (`< 10ms`, `< 50ms`, ...), which failed under load and
//! in coverage-instrumented builds (#516, #833). They now check what is deterministic at this
//! scale: exact counts, order, and which entry a query returns. Timing belongs in a bench.

use crate::event::{Category, Diagnostic, Severity};
use crate::{Core, StreamId};
use std::sync::Arc;

const N: u64 = 10_000;

fn diagnostic(i: u64) -> Diagnostic {
    Diagnostic {
        id: i,
        severity: Severity::Error,
        stream_id: StreamId::A,
        message: format!("Diagnostic {}", i),
        category: Category::Bitstream,
        offset_bytes: i * 1000,
        timestamp_ms: i * 33,
        frame_index: Some(i as usize),
        count: 1,
        impact_score: 85,
    }
}

/// A core whose stream A holds `N` diagnostics built by `make`.
fn core_with(make: impl Fn(u64) -> Diagnostic) -> Arc<Core> {
    let core = Arc::new(Core::new());
    let stream = core.get_stream(StreamId::A);
    let mut state = stream.write();
    for i in 0..N {
        state.add_diagnostic(make(i));
    }
    drop(state);
    core
}

fn severity_cycle(i: u64) -> Severity {
    match i % 4 {
        0 => Severity::Fatal,
        1 => Severity::Error,
        2 => Severity::Warn,
        _ => Severity::Info,
    }
}

#[test]
fn test_performance_add_10k_diagnostics() {
    let core = core_with(|i| Diagnostic {
        severity: severity_cycle(i),
        impact_score: 50 + (i % 50) as u8,
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    assert_eq!(state.diagnostics.len(), N as usize);
    // Appended in insertion order, nothing merged or dropped.
    for (pos, d) in state.diagnostics.iter().enumerate() {
        assert_eq!(d.id, pos as u64);
        assert_eq!(d.severity, severity_cycle(pos as u64));
        assert_eq!(d.offset_bytes, pos as u64 * 1000);
    }
}

#[test]
fn test_performance_filter_10k_diagnostics() {
    let core = core_with(|i| Diagnostic {
        severity: if i % 10 == 0 {
            Severity::Error
        } else {
            Severity::Info
        },
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    let errors = state.diagnostics_by_severity(Severity::Error);
    assert_eq!(errors.len(), 1_000);
    assert!(errors.iter().all(|d| d.id % 10 == 0));
    // The filter keeps stream order.
    assert!(errors.windows(2).all(|w| w[0].id < w[1].id));
    assert_eq!(state.diagnostics_by_severity(Severity::Info).len(), 9_000);
    assert!(state.diagnostics_by_severity(Severity::Fatal).is_empty());
}

#[test]
fn test_performance_sort_10k_diagnostics() {
    let core = core_with(|i| Diagnostic {
        impact_score: ((i * 17) % 100) as u8,
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let mut sorted = stream.read().diagnostics.clone();
    sorted.sort_by_key(|d| std::cmp::Reverse(d.impact_score));

    assert_eq!(sorted.len(), N as usize);
    assert!(sorted
        .windows(2)
        .all(|w| w[0].impact_score >= w[1].impact_score));
    assert_eq!(sorted[0].impact_score, 99);
    assert_eq!(sorted[sorted.len() - 1].impact_score, 0);
    // 17 is coprime with 100, so each score appears exactly N / 100 times.
    assert_eq!(sorted.iter().filter(|d| d.impact_score == 42).count(), 100);
    // Stable sort: equal scores keep ascending ids.
    assert!(sorted
        .windows(2)
        .filter(|w| w[0].impact_score == w[1].impact_score)
        .all(|w| w[0].id < w[1].id));
}

#[test]
fn test_performance_concurrent_read_access() {
    let core = core_with(diagnostic);

    std::thread::scope(|s| {
        for _ in 0..4 {
            let core = Arc::clone(&core);
            s.spawn(move || {
                let stream = core.get_stream(StreamId::A);
                for _ in 0..25 {
                    let state = stream.read();
                    assert_eq!(state.diagnostics.len(), N as usize);
                    assert_eq!(state.diagnostics[1234].id, 1234);
                }
            });
        }
    });
}

#[test]
fn test_performance_memory_usage_estimate() {
    let core = core_with(|i| Diagnostic {
        message: "This is a diagnostic message".to_string(),
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();
    assert_eq!(state.diagnostics.len(), N as usize);

    // Inline size plus the message heap bytes: a deterministic bound, not a timing.
    let bytes = state.diagnostics.capacity() * std::mem::size_of::<Diagnostic>()
        + state
            .diagnostics
            .iter()
            .map(|d| d.message.capacity())
            .sum::<usize>();
    assert!(bytes < 4 * 1024 * 1024, "10k diagnostics use {bytes} bytes");
}

#[test]
fn test_performance_burst_detection_10k() {
    let core = core_with(|i| Diagnostic {
        count: if i % 100 == 0 { 5 } else { 1 },
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    let bursts: Vec<_> = state.diagnostics.iter().filter(|d| d.count > 1).collect();
    assert_eq!(bursts.len(), 100);
    assert!(bursts.iter().all(|d| d.id % 100 == 0 && d.count == 5));
}

#[test]
fn test_performance_timestamp_search() {
    let core = core_with(diagnostic);
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    // 150_000 / 33 = 4545.45: 4545 * 33 = 149_985 (15 away) beats 4546 * 33 = 150_018 (18 away).
    let closest = state
        .diagnostics
        .iter()
        .min_by_key(|d| d.timestamp_ms.abs_diff(150_000))
        .unwrap();
    assert_eq!(closest.id, 4545);
    assert_eq!(closest.timestamp_ms, 149_985);

    // Past the last timestamp the last entry is the nearest.
    let last = state
        .diagnostics
        .iter()
        .min_by_key(|d| d.timestamp_ms.abs_diff(u64::MAX))
        .unwrap();
    assert_eq!(last.id, N - 1);
}

#[test]
fn test_performance_frame_range_query() {
    let core = core_with(|i| Diagnostic {
        frame_index: if i % 1000 == 999 {
            None
        } else {
            Some(i as usize)
        },
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    let in_range: Vec<_> = state
        .diagnostics
        .iter()
        .filter(|d| d.frame_index.is_some_and(|f| (4000..=6000).contains(&f)))
        .collect();
    // 4000..=6000 is 2001 frames, minus 4999 and 5999 that carry no frame index.
    assert_eq!(in_range.len(), 1999);
    assert_eq!(in_range.first().unwrap().id, 4000);
    assert_eq!(in_range.last().unwrap().id, 6000);
}

#[test]
fn test_performance_impact_histogram() {
    let core = core_with(|i| Diagnostic {
        impact_score: (i % 100) as u8,
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    let mut histogram = [0usize; 10];
    for d in &state.diagnostics {
        histogram[((d.impact_score / 10) as usize).min(9)] += 1;
    }
    assert_eq!(histogram, [1_000; 10]);
}

#[test]
fn test_performance_category_distribution() {
    const CATEGORIES: [Category; 6] = [
        Category::Container,
        Category::Bitstream,
        Category::Decode,
        Category::Metric,
        Category::IO,
        Category::Worker,
    ];
    let core = core_with(|i| Diagnostic {
        category: CATEGORIES[(i % 6) as usize],
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    let counts: Vec<usize> = CATEGORIES
        .iter()
        .map(|c| {
            state
                .diagnostics
                .iter()
                .filter(|d| d.category == *c)
                .count()
        })
        .collect();
    // 10_000 = 6 * 1666 + 4: the first four categories get one extra.
    assert_eq!(counts, [1667, 1667, 1667, 1667, 1666, 1666]);
}

#[test]
fn test_performance_clear_large_diagnostic_set() {
    let core = core_with(diagnostic);
    let stream = core.get_stream(StreamId::A);
    assert_eq!(stream.read().diagnostics.len(), N as usize);

    stream.write().clear_diagnostics();
    assert!(stream.read().diagnostics.is_empty());
    assert!(stream
        .read()
        .diagnostics_by_severity(Severity::Error)
        .is_empty());

    // Stream B is a separate store and is untouched.
    assert!(core.get_stream(StreamId::B).read().diagnostics.is_empty());

    // The stream keeps working after a clear.
    stream.write().add_diagnostic(diagnostic(7));
    assert_eq!(stream.read().diagnostics.len(), 1);
    assert_eq!(stream.read().diagnostics[0].id, 7);
}

#[test]
fn test_performance_severity_count_aggregation() {
    let core = core_with(|i| Diagnostic {
        severity: severity_cycle(i),
        ..diagnostic(i)
    });
    let stream = core.get_stream(StreamId::A);
    let state = stream.read();

    for severity in [
        Severity::Fatal,
        Severity::Error,
        Severity::Warn,
        Severity::Info,
    ] {
        let found = state.diagnostics_by_severity(severity);
        assert_eq!(found.len(), 2_500, "{severity:?}");
        assert!(found.iter().all(|d| d.severity == severity));
    }
}
