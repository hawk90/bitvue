// Worker module tests
//
// Per generate-tests skill: Arrange-Act-Assert pattern with fixtures
// and edge case coverage.

use super::*;
use std::path::PathBuf;

// ============================================================================
// Fixtures
// ============================================================================

/// Create a test path
fn create_test_path() -> PathBuf {
    PathBuf::from("/tmp/test.ivf")
}

/// Create a test ParseContainer job
fn create_test_parse_job(stream_id: StreamId, request_id: u64) -> Job {
    Job::ParseContainer {
        stream_id,
        path: create_test_path(),
        request_id,
    }
}

/// Create a test DecodeFrame job
fn create_test_decode_job(stream_id: StreamId, frame_index: usize, request_id: u64) -> Job {
    Job::DecodeFrame {
        stream_id,
        frame_index,
        request_id,
    }
}

// ============================================================================
// Job Enum Tests
// ============================================================================

#[cfg(test)]
mod job_enum_tests {
    use super::*;

    #[test]
    fn test_job_parse_container() {
        // Arrange & Act
        let job = Job::ParseContainer {
            stream_id: StreamId::A,
            path: create_test_path(),
            request_id: 1,
        };

        // Assert
        assert!(matches!(job, Job::ParseContainer { .. }));
        assert_eq!(job.stream_id(), StreamId::A);
        assert_eq!(job.request_id(), 1);
    }

    #[test]
    fn test_job_parse_units() {
        // Arrange & Act
        let job = Job::ParseUnits {
            stream_id: StreamId::B,
            request_id: 2,
        };

        // Assert
        assert_eq!(job.stream_id(), StreamId::B);
        assert_eq!(job.request_id(), 2);
    }

    #[test]
    fn test_job_build_syntax_tree() {
        // Arrange & Act
        let job = Job::BuildSyntaxTree {
            stream_id: StreamId::A,
            unit_offset: 1000,
            request_id: 3,
        };

        // Assert
        assert_eq!(job.stream_id(), StreamId::A);
        assert_eq!(job.request_id(), 3);
    }

    #[test]
    fn test_job_decode_frame() {
        // Arrange & Act
        let job = Job::DecodeFrame {
            stream_id: StreamId::A,
            frame_index: 10,
            request_id: 4,
        };

        // Assert
        assert!(matches!(job, Job::DecodeFrame { .. }));
        assert_eq!(job.stream_id(), StreamId::A);
        assert_eq!(job.request_id(), 4);
    }

    #[test]
    fn test_job_render_overlay() {
        // Arrange & Act
        let job = Job::RenderOverlay {
            stream_id: StreamId::B,
            frame_index: 20,
            request_id: 5,
        };

        // Assert
        assert!(matches!(job, Job::RenderOverlay { .. }));
    }

    #[test]
    fn test_job_is_decode_convert_decode() {
        // Arrange
        let job = Job::DecodeFrame {
            stream_id: StreamId::A,
            frame_index: 10,
            request_id: 1,
        };

        // Act & Assert
        assert!(job.is_decode_convert());
    }

    #[test]
    fn test_job_is_decode_convert_overlay() {
        // Arrange
        let job = Job::RenderOverlay {
            stream_id: StreamId::A,
            frame_index: 10,
            request_id: 1,
        };

        // Act & Assert
        assert!(job.is_decode_convert());
    }

    #[test]
    fn test_job_is_decode_convert_parse() {
        // Arrange
        let job = Job::ParseContainer {
            stream_id: StreamId::A,
            path: create_test_path(),
            request_id: 1,
        };

        // Act & Assert
        assert!(!job.is_decode_convert());
    }
}

// ============================================================================
// JobPriority Tests
// ============================================================================

#[cfg(test)]
mod job_priority_tests {
    use super::*;

    #[test]
    fn test_job_priority_values() {
        // Arrange & Act
        let low = JobPriority::Low;
        let normal = JobPriority::Normal;
        let high = JobPriority::High;

        // Assert
        assert_eq!(low as u8, 1);
        assert_eq!(normal as u8, 2);
        assert_eq!(high as u8, 3);
    }

    #[test]
    fn test_job_priority_ordering() {
        // Arrange
        let low = JobPriority::Low;
        let normal = JobPriority::Normal;
        let high = JobPriority::High;

        // Assert
        assert!(low < normal);
        assert!(normal < high);
        assert!(low < high);
    }

    #[test]
    fn test_job_priority_equality() {
        // Arrange
        let normal1 = JobPriority::Normal;
        let normal2 = JobPriority::Normal;
        let high = JobPriority::High;

        // Assert
        assert_eq!(normal1, normal2);
        assert_ne!(normal1, high);
    }
}

// ============================================================================
// JobState Tests
// ============================================================================

#[cfg(test)]
mod job_state_tests {
    use super::*;

    #[test]
    fn test_job_state_all_values() {
        // Arrange & Act
        let states = [
            JobState::Queued,
            JobState::InFlight,
            JobState::Completed,
            JobState::Cancelled,
            JobState::Discarded,
        ];

        // Assert - All states exist
        assert_eq!(states.len(), 5);
    }

    #[test]
    fn test_job_state_equality() {
        // Arrange
        let queued1 = JobState::Queued;
        let queued2 = JobState::Queued;
        let in_flight = JobState::InFlight;

        // Assert
        assert_eq!(queued1, queued2);
        assert_ne!(queued1, in_flight);
    }
}

// ============================================================================
// StreamQueue Tests
// ============================================================================

#[cfg(test)]
mod stream_queue_tests {
    

    // Note: StreamQueue is private to worker module
    // We test it indirectly through AsyncJobManager
}

// ============================================================================
// AsyncJobManager Tests
// ============================================================================

#[cfg(test)]
mod async_job_manager_tests {
    use super::*;

    #[test]
    fn test_async_job_manager_new() {
        // Arrange & Act
        let manager = AsyncJobManager::new();

        // Assert
        assert_eq!(manager.current_request_id(StreamId::A), 0);
        assert_eq!(manager.current_request_id(StreamId::B), 0);
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
        assert_eq!(manager.in_flight_count(StreamId::B), 0);
    }

    #[test]
    fn test_async_job_manager_default() {
        // Arrange & Act
        let manager = AsyncJobManager::default();

        // Assert
        assert_eq!(manager.current_request_id(StreamId::A), 0);
        assert_eq!(manager.current_request_id(StreamId::B), 0);
    }

    #[test]
    fn test_increment_request_id_stream_a() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act
        let id1 = manager.increment_request_id(StreamId::A);
        let id2 = manager.increment_request_id(StreamId::A);

        // Assert
        assert_eq!(id1, 1);
        assert_eq!(id2, 2);
        assert_eq!(manager.current_request_id(StreamId::A), 2);
    }

    #[test]
    fn test_increment_request_id_stream_b() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act
        let id1 = manager.increment_request_id(StreamId::B);
        let id2 = manager.increment_request_id(StreamId::B);

        // Assert
        assert_eq!(id1, 1);
        assert_eq!(id2, 2);
        assert_eq!(manager.current_request_id(StreamId::B), 2);
    }

    #[test]
    fn test_increment_request_id_independent_streams() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act
        let id_a = manager.increment_request_id(StreamId::A);
        let id_b = manager.increment_request_id(StreamId::B);
        let id_a2 = manager.increment_request_id(StreamId::A);

        // Assert - Streams have independent request IDs
        assert_eq!(id_a, 1);
        assert_eq!(id_b, 1);
        assert_eq!(id_a2, 2);
        assert_eq!(manager.current_request_id(StreamId::A), 2);
        assert_eq!(manager.current_request_id(StreamId::B), 1);
    }

    #[test]
    fn test_submit_job_starts_immediately() {
        // Arrange
        let manager = AsyncJobManager::new();
        let job = create_test_parse_job(StreamId::A, 1);

        // Act
        manager.submit(job);

        // Assert - Job should start immediately (in-flight < 2)
        assert_eq!(manager.in_flight_count(StreamId::A), 1);
    }

    #[test]
    fn test_submit_multiple_jobs() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act - Submit 2 jobs
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Assert - Both should be in-flight (max is 2)
        assert_eq!(manager.in_flight_count(StreamId::A), 2);
    }

    #[test]
    fn test_submit_third_job_queues() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act - Submit 3 jobs
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Assert - Third job should queue (max in-flight is 2)
        assert_eq!(manager.in_flight_count(StreamId::A), 2);
        assert!(manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn test_complete_job_reduces_in_flight() {
        // Arrange
        let manager = AsyncJobManager::new();
        let job = create_test_parse_job(StreamId::A, 0); // request_id must match current (0)
        manager.submit(job.clone());

        // Act
        let result = manager.complete_job(&job);

        // Assert
        assert!(result); // Result was current
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
    }

    #[test]
    fn test_complete_job_starts_queued() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Fill in-flight
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Queue third job
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Complete first job
        let job1 = create_test_parse_job(StreamId::A, 1);
        manager.complete_job(&job1);

        // Assert - Queued job should start
        assert_eq!(manager.in_flight_count(StreamId::A), 2);
    }

    #[test]
    fn test_complete_stale_job_discarded() {
        // Arrange
        let manager = AsyncJobManager::new();
        let job = create_test_parse_job(StreamId::A, 0); // request_id 0 (matches current)
        manager.submit(job.clone());

        // Increment request ID (makes job stale)
        manager.increment_request_id(StreamId::A); // Now request_id is 1

        // Act
        let result = manager.complete_job(&job);

        // Assert - Stale result should be discarded
        assert!(!result);
        assert_eq!(manager.in_flight_count(StreamId::A), 0); // Job removed as stale
    }

    #[test]
    fn test_scrub_cancels_decode_convert() {
        // Arrange
        let manager = AsyncJobManager::new();
        let decode_job = create_test_decode_job(StreamId::A, 10, 1);
        let overlay_job = Job::RenderOverlay {
            stream_id: StreamId::A,
            frame_index: 10,
            request_id: 1,
        };

        manager.submit(decode_job.clone());
        manager.submit(overlay_job.clone());

        // Act
        manager.scrub(StreamId::A);

        // Assert - In-flight count should be 0 after scrub
        // Note: The actual implementation cancels in-flight decode/convert jobs
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
    }

    #[test]
    fn test_cancel_all_clears_queue() {
        // Arrange
        let manager = AsyncJobManager::new();
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Act
        manager.cancel_all(StreamId::A);

        // Assert
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
        assert!(!manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn test_increment_request_id_cancels_pending() {
        // Arrange
        let manager = AsyncJobManager::new();
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Act
        manager.increment_request_id(StreamId::A);

        // Assert - All jobs should be cancelled
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
    }

    #[test]
    fn test_has_pending_work_true() {
        // Arrange
        let manager = AsyncJobManager::new();
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Act & Assert
        assert!(manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn test_has_pending_work_false() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act & Assert
        assert!(!manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn test_is_result_current_true() {
        // Arrange
        let manager = AsyncJobManager::new();
        let job = create_test_parse_job(StreamId::A, 0); // request_id matches initial

        // Act & Assert
        assert!(manager.is_result_current(&job));
    }

    #[test]
    fn test_is_result_current_false() {
        // Arrange
        let manager = AsyncJobManager::new();
        let job = create_test_parse_job(StreamId::A, 5); // request_id doesn't match

        // Act & Assert
        assert!(!manager.is_result_current(&job));
    }

    #[test]
    fn test_latest_wins_queue_behavior() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Fill in-flight
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Queue multiple jobs (latest wins)
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));

        // Assert - Only 2 in-flight, 1 queued (latest)
        assert_eq!(manager.in_flight_count(StreamId::A), 2);
        assert!(manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn test_separate_stream_queues() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act - Submit jobs to both streams
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::B, 1));
        manager.submit(create_test_parse_job(StreamId::A, 1));
        manager.submit(create_test_parse_job(StreamId::B, 1));

        // Assert - Each stream has independent queue
        assert_eq!(manager.in_flight_count(StreamId::A), 2);
        assert_eq!(manager.in_flight_count(StreamId::B), 2);
    }
}

// ============================================================================
// JobManager Type Alias Tests
// ============================================================================

#[cfg(test)]
mod job_manager_alias_tests {
    use super::*;

    #[test]
    fn test_job_manager_is_async_job_manager() {
        // Arrange & Act
        let manager: JobManager = JobManager::new();

        // Assert - JobManager is just an alias
        assert_eq!(manager.current_request_id(StreamId::A), 0);
        assert_eq!(manager.current_request_id(StreamId::B), 0);
    }
}

// ============================================================================
// Edge Cases
// ============================================================================

#[cfg(test)]
mod edge_case_tests {
    use super::*;

    #[test]
    fn test_zero_frame_index() {
        // Arrange & Act
        let job = Job::DecodeFrame {
            stream_id: StreamId::A,
            frame_index: 0,
            request_id: 1,
        };

        // Assert
        assert_eq!(job.stream_id(), StreamId::A);
        assert_eq!(job.request_id(), 1);
    }

    #[test]
    fn test_large_frame_index() {
        // Arrange & Act
        let job = Job::DecodeFrame {
            stream_id: StreamId::A,
            frame_index: 999999,
            request_id: 1,
        };

        // Assert
        assert_eq!(job.stream_id(), StreamId::A);
    }

    #[test]
    fn test_large_request_id() {
        // Arrange & Act
        let job = Job::ParseContainer {
            stream_id: StreamId::A,
            path: create_test_path(),
            request_id: u64::MAX,
        };

        // Assert
        assert_eq!(job.request_id(), u64::MAX);
    }

    #[test]
    fn test_multiple_scrub_operations() {
        // Arrange
        let manager = AsyncJobManager::new();
        manager.submit(create_test_decode_job(StreamId::A, 10, 1));

        // Act - Multiple scrub operations
        manager.scrub(StreamId::A);
        manager.scrub(StreamId::A);
        manager.scrub(StreamId::A);

        // Assert - Should handle gracefully
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
    }

    #[test]
    fn test_complete_job_on_empty_queue() {
        // Arrange
        let manager = AsyncJobManager::new();
        let job = create_test_parse_job(StreamId::A, 1);

        // Act - Complete job that was never submitted
        let result = manager.complete_job(&job);

        // Assert - Should return false (job not found)
        assert!(!result);
    }

    #[test]
    fn test_rapid_submit_complete_cycles() {
        // Arrange
        let manager = AsyncJobManager::new();

        // Act - Rapid submit/complete cycles
        for _i in 0..10 {
            let job = create_test_parse_job(StreamId::A, 0); // Always use request_id 0
            manager.submit(job.clone());
            manager.complete_job(&job);
        }

        // Assert - Should handle gracefully
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
    }
}

// ============================================================================
// Spawn (Actual Execution) Tests
// ============================================================================

#[cfg(test)]
mod spawn_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn test_spawn_executes_work() {
        // Arrange
        let manager = AsyncJobManager::new();
        let executed = Arc::new(AtomicBool::new(false));
        let executed_clone = executed.clone();
        let job = create_test_parse_job(StreamId::A, 0);

        // Act
        manager.spawn(job, move || {
            executed_clone.store(true, Ordering::SeqCst);
        });

        // Wait for the work to run AND for the manager to retire the job (max 1s).
        // The worker flips `executed` before it decrements the in-flight count, so
        // polling only `executed` races with the bookkeeping on slow CI runners.
        let start = std::time::Instant::now();
        while (!executed.load(Ordering::SeqCst) || manager.in_flight_count(StreamId::A) != 0)
            && start.elapsed().as_millis() < 1000
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Assert
        assert!(executed.load(Ordering::SeqCst), "Work function should have been executed");
        assert_eq!(manager.in_flight_count(StreamId::A), 0, "Job should be complete");
    }

    #[test]
    fn test_spawn_queued_work_runs_after_slot_opens() {
        // Arrange
        let manager = AsyncJobManager::new();
        let count = Arc::new(AtomicUsize::new(0));

        // Fill both in-flight slots
        let job1 = create_test_decode_job(StreamId::A, 1, 0);
        let job2 = create_test_decode_job(StreamId::A, 2, 0);
        manager.submit(job1.clone());
        manager.submit(job2.clone());
        assert_eq!(manager.in_flight_count(StreamId::A), 2);

        // Queue a third job via spawn (should be queued, not run yet)
        let count_clone = count.clone();
        let job3 = create_test_decode_job(StreamId::A, 3, 0);
        manager.spawn(job3.clone(), move || {
            count_clone.fetch_add(1, Ordering::SeqCst);
        });

        // Third job should be queued, not yet executed
        assert_eq!(manager.in_flight_count(StreamId::A), 2);

        // Complete one in-flight job — this should trigger the queued spawn
        manager.complete_job(&job1);

        // Wait for the queued job to run
        let start = std::time::Instant::now();
        while count.load(Ordering::SeqCst) == 0 && start.elapsed().as_millis() < 1000 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        // Assert
        assert_eq!(count.load(Ordering::SeqCst), 1, "Queued work should have run after slot opened");
    }

    #[test]
    fn test_spawn_cloneable() {
        // Assert that AsyncJobManager is Clone (used by spawn internals)
        let manager = AsyncJobManager::new();
        let cloned = manager.clone();
        assert_eq!(
            manager.current_request_id(StreamId::A),
            cloned.current_request_id(StreamId::A)
        );
    }
}

// ============================================================================
// Audit U02 (#776): accessors, queue edges, poisoned lock, concurrency, model
// ============================================================================

/// One job of every variant, with distinct stream/request ids so a wrong match arm shows.
fn every_job_variant() -> Vec<(Job, StreamId, u64, bool)> {
    vec![
        (create_test_parse_job(StreamId::B, 11), StreamId::B, 11, false),
        (
            Job::ParseUnits {
                stream_id: StreamId::A,
                request_id: 12,
            },
            StreamId::A,
            12,
            false,
        ),
        (
            Job::BuildSyntaxTree {
                stream_id: StreamId::B,
                unit_offset: 7,
                request_id: 13,
            },
            StreamId::B,
            13,
            false,
        ),
        (
            Job::BuildTimelineIndex {
                stream_id: StreamId::A,
                request_id: 14,
            },
            StreamId::A,
            14,
            false,
        ),
        (
            Job::BuildPlotLOD {
                stream_id: StreamId::B,
                zoom_level: 3,
                request_id: 15,
            },
            StreamId::B,
            15,
            false,
        ),
        (
            Job::DecodeThumbnails {
                stream_id: StreamId::A,
                request_id: 16,
            },
            StreamId::A,
            16,
            false,
        ),
        (create_test_decode_job(StreamId::B, 5, 17), StreamId::B, 17, true),
        (
            Job::RenderOverlay {
                stream_id: StreamId::A,
                frame_index: 5,
                request_id: 18,
            },
            StreamId::A,
            18,
            true,
        ),
        (
            Job::ComputeMetrics {
                stream_id: StreamId::B,
                request_id: 19,
            },
            StreamId::B,
            19,
            false,
        ),
    ]
}

/// Waits for `cond` with a deadline. Not a sleep-as-sync: it re-checks a condition and fails
/// loudly instead of assuming a fixed delay was long enough.
fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::yield_now();
    }
}

/// Poisons the manager's queue mutex the way a panicking holder would.
fn poison(manager: &AsyncJobManager) {
    let queues = manager.stream_queues.clone();
    let _ = std::thread::spawn(move || {
        let _guard = queues.lock().unwrap();
        panic!("poison the queue mutex");
    })
    .join();
    assert!(manager.stream_queues.is_poisoned());
}

#[cfg(test)]
mod audit_job_accessor_tests {
    use super::*;

    #[test]
    fn stream_id_request_id_and_decode_convert_match_every_variant() {
        for (job, stream, request, decode_convert) in every_job_variant() {
            assert_eq!(job.stream_id(), stream, "{job:?}");
            assert_eq!(job.request_id(), request, "{job:?}");
            assert_eq!(job.is_decode_convert(), decode_convert, "{job:?}");
        }
    }
}

#[cfg(test)]
mod audit_stream_queue_tests {
    use super::*;

    #[test]
    fn try_dequeue_holds_queued_work_while_two_jobs_are_in_flight() {
        let mut queue = StreamQueue::new();
        queue.mark_in_flight(create_test_decode_job(StreamId::A, 1, 0));
        queue.mark_in_flight(create_test_decode_job(StreamId::A, 2, 0));
        queue.enqueue(create_test_decode_job(StreamId::A, 3, 0), None);

        assert!(queue.try_dequeue().is_none(), "third job must wait for a free slot");
        assert!(queue.latest_work.is_some(), "the queued job is kept, not dropped");

        queue.complete_job(&create_test_decode_job(StreamId::A, 1, 0));
        let (job, work) = queue.try_dequeue().expect("slot free now");
        assert_eq!(job, create_test_decode_job(StreamId::A, 3, 0));
        assert!(work.is_none(), "tracking-only enqueue carries no work fn");
    }

    #[test]
    fn cancel_decode_convert_drops_a_queued_decode_job() {
        let mut queue = StreamQueue::new();
        queue.enqueue(create_test_decode_job(StreamId::A, 3, 0), None);
        queue.cancel_decode_convert();
        assert!(queue.latest_work.is_none());
        assert!(!queue.has_pending_work());
    }

    #[test]
    fn cancel_decode_convert_keeps_a_queued_non_decode_job() {
        let mut queue = StreamQueue::new();
        queue.enqueue(create_test_parse_job(StreamId::A, 0), None);
        queue.cancel_decode_convert();
        assert_eq!(
            queue.latest_work.as_ref().map(|(job, _)| job.clone()),
            Some(create_test_parse_job(StreamId::A, 0))
        );
    }

    #[test]
    fn cancel_decode_convert_keeps_in_flight_non_decode_jobs_and_count() {
        let mut queue = StreamQueue::new();
        queue.mark_in_flight(create_test_parse_job(StreamId::A, 0));
        queue.mark_in_flight(create_test_decode_job(StreamId::A, 1, 0));
        queue.cancel_decode_convert();
        assert_eq!(queue.in_flight, vec![create_test_parse_job(StreamId::A, 0)]);
        assert_eq!(queue.in_flight_count(), 1, "atomic count follows the vector");
    }
}

#[cfg(test)]
mod audit_manager_edge_tests {
    use super::*;

    #[test]
    fn complete_job_of_an_unknown_current_job_reports_current() {
        // `complete_job` answers "is this result current", not "was it tracked".
        let manager = AsyncJobManager::new();
        assert!(manager.complete_job(&create_test_parse_job(StreamId::A, 0)));
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
    }

    #[test]
    fn scrub_keeps_in_flight_non_decode_jobs() {
        let manager = AsyncJobManager::new();
        manager.submit(create_test_parse_job(StreamId::A, 0));
        manager.submit(create_test_decode_job(StreamId::A, 1, 0));
        manager.scrub(StreamId::A);
        assert_eq!(manager.in_flight_count(StreamId::A), 1);
        assert!(manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn scrub_and_cancel_all_leave_the_other_stream_alone() {
        let manager = AsyncJobManager::new();
        manager.submit(create_test_decode_job(StreamId::A, 1, 0));
        manager.submit(create_test_decode_job(StreamId::B, 1, 0));
        manager.scrub(StreamId::A);
        assert_eq!(manager.in_flight_count(StreamId::B), 1);
        manager.cancel_all(StreamId::A);
        assert_eq!(manager.in_flight_count(StreamId::B), 1);
    }

    #[test]
    fn increment_request_id_returns_the_new_id_and_makes_old_results_stale() {
        let manager = AsyncJobManager::new();
        let old = create_test_parse_job(StreamId::B, 0);
        assert!(manager.is_result_current(&old));
        assert_eq!(manager.increment_request_id(StreamId::B), 1);
        assert_eq!(manager.increment_request_id(StreamId::B), 2);
        assert!(!manager.is_result_current(&old));
        assert!(manager.is_result_current(&create_test_parse_job(StreamId::B, 2)));
        assert_eq!(manager.current_request_id(StreamId::A), 0);
    }

    #[test]
    fn complete_job_promotes_the_queued_job_into_the_freed_slot() {
        let manager = AsyncJobManager::new();
        let first = create_test_decode_job(StreamId::A, 1, 0);
        manager.submit(first.clone());
        manager.submit(create_test_decode_job(StreamId::A, 2, 0));
        manager.submit(create_test_decode_job(StreamId::A, 3, 0));

        assert!(manager.complete_job(&first));
        let queues = manager.stream_queues.lock().unwrap();
        assert!(queues[0].latest_work.is_none(), "queued job left the queue");
        assert_eq!(
            queues[0].in_flight,
            vec![
                create_test_decode_job(StreamId::A, 2, 0),
                create_test_decode_job(StreamId::A, 3, 0)
            ]
        );
    }

    #[test]
    fn a_stale_job_submitted_after_increment_keeps_its_slot_forever() {
        // #1050: `complete_job` returns early for a stale job without removing it, so a
        // job whose request id went stale between reading it and `submit` holds an in-flight
        // slot until the next `increment_request_id`. Current behaviour, asserted so a fix
        // flips this test.
        let manager = AsyncJobManager::new();
        manager.increment_request_id(StreamId::A); // current = 1
        let stale = create_test_decode_job(StreamId::A, 1, 0);
        manager.submit(stale.clone());
        assert!(!manager.complete_job(&stale));
        assert_eq!(manager.in_flight_count(StreamId::A), 1, "slot leaked (#1050)");
    }

    #[test]
    fn completing_one_of_two_identical_jobs_frees_both_slots() {
        // #1050: `StreamQueue::complete_job` uses `retain(|j| j != job)`, so one
        // completion removes every equal descriptor. Current behaviour asserted.
        let manager = AsyncJobManager::new();
        let job = create_test_decode_job(StreamId::A, 4, 0);
        manager.submit(job.clone());
        manager.submit(job.clone());
        assert_eq!(manager.in_flight_count(StreamId::A), 2);
        assert!(manager.complete_job(&job));
        assert_eq!(manager.in_flight_count(StreamId::A), 0, "expected 1 (#1050)");
    }

    #[test]
    fn a_scrubbed_job_still_completes_as_current() {
        // #1050: scrub drops the tracking entry but not the request id, so the
        // cancelled job's late result is still accepted. Current behaviour asserted.
        let manager = AsyncJobManager::new();
        let job = create_test_decode_job(StreamId::A, 4, 0);
        manager.submit(job.clone());
        manager.scrub(StreamId::A);
        assert!(manager.complete_job(&job), "expected false (#1050)");
    }
}

#[cfg(test)]
mod audit_poisoned_lock_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn increment_request_id_still_counts_with_a_poisoned_lock() {
        let manager = AsyncJobManager::new();
        poison(&manager);
        assert_eq!(manager.increment_request_id(StreamId::A), 1);
        assert_eq!(manager.current_request_id(StreamId::A), 1);
    }

    #[test]
    fn queries_report_nothing_with_a_poisoned_lock() {
        let manager = AsyncJobManager::new();
        manager.submit(create_test_decode_job(StreamId::A, 1, 0));
        poison(&manager);
        assert_eq!(manager.in_flight_count(StreamId::A), 0);
        assert!(!manager.has_pending_work(StreamId::A));
    }

    #[test]
    fn submit_scrub_and_cancel_all_are_no_ops_with_a_poisoned_lock() {
        let manager = AsyncJobManager::new();
        manager.submit(create_test_decode_job(StreamId::A, 1, 0));
        poison(&manager);
        manager.submit(create_test_decode_job(StreamId::A, 2, 0));
        manager.scrub(StreamId::A);
        manager.cancel_all(StreamId::A);
        // The state behind the poison is untouched by all three calls.
        let queues = manager.stream_queues.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(queues[0].in_flight, vec![create_test_decode_job(StreamId::A, 1, 0)]);
    }

    #[test]
    fn spawn_drops_the_work_with_a_poisoned_lock() {
        let manager = AsyncJobManager::new();
        poison(&manager);
        let ran = Arc::new(AtomicBool::new(false));
        let ran_in_job = ran.clone();
        // The closure is dropped inside `spawn` (no thread is started), so `ran` can be
        // checked right away.
        manager.spawn(create_test_parse_job(StreamId::A, 0), move || {
            ran_in_job.store(true, Ordering::SeqCst)
        });
        assert_eq!(Arc::strong_count(&ran), 1, "closure dropped, not kept or run");
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn complete_job_reports_a_stale_job_current_with_a_poisoned_lock() {
        // #1050: the request-id check sits inside the lock, so a poisoned lock skips
        // it and returns true for a stale job. Current behaviour asserted.
        let manager = AsyncJobManager::new();
        manager.increment_request_id(StreamId::A);
        poison(&manager);
        assert!(manager.complete_job(&create_test_parse_job(StreamId::A, 0)));
    }
}

#[cfg(test)]
mod audit_spawn_concurrency_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Barrier, Mutex as StdMutex};
    use std::time::Duration;

    const RECV: Duration = Duration::from_secs(10);

    /// Sends on drop: tells the test when a queued closure was thrown away.
    struct DropSignal(mpsc::Sender<&'static str>, &'static str);
    impl Drop for DropSignal {
        fn drop(&mut self) {
            let _ = self.0.send(self.1);
        }
    }

    #[test]
    fn at_most_two_spawned_jobs_run_and_the_third_starts_when_one_finishes() {
        let manager = AsyncJobManager::new();
        let (started_tx, started_rx) = mpsc::channel::<usize>();
        let mut gates = Vec::new();
        for i in 0..3 {
            let (gate_tx, gate_rx) = mpsc::channel::<()>();
            gates.push(gate_tx);
            let started = started_tx.clone();
            manager.spawn(create_test_decode_job(StreamId::A, i, 0), move || {
                started.send(i).unwrap();
                gate_rx.recv().unwrap();
            });
        }

        let mut first_two = vec![started_rx.recv_timeout(RECV).unwrap()];
        first_two.push(started_rx.recv_timeout(RECV).unwrap());
        first_two.sort_unstable();
        assert_eq!(first_two, vec![0, 1]);
        // Job 2 is queued: it can only start after a slot is freed below.
        assert!(started_rx.try_recv().is_err());
        assert_eq!(manager.in_flight_count(StreamId::A), 2);

        gates[0].send(()).unwrap();
        assert_eq!(started_rx.recv_timeout(RECV).unwrap(), 2);

        gates[1].send(()).unwrap();
        gates[2].send(()).unwrap();
        wait_until("all spawned jobs retired", || {
            !manager.has_pending_work(StreamId::A)
        });
    }

    #[test]
    fn a_newer_queued_spawn_replaces_and_drops_the_older_one() {
        let manager = AsyncJobManager::new();
        manager.submit(create_test_decode_job(StreamId::A, 1, 0));
        let blocker = create_test_decode_job(StreamId::A, 2, 0);
        manager.submit(blocker.clone());

        let (tx, rx) = mpsc::channel::<&'static str>();
        let older = DropSignal(tx.clone(), "older dropped");
        let ran_tx = tx.clone();
        manager.spawn(create_test_decode_job(StreamId::A, 3, 0), move || {
            let _keep = older;
            ran_tx.send("older ran").unwrap();
        });
        let newer_tx = tx.clone();
        manager.spawn(create_test_decode_job(StreamId::A, 4, 0), move || {
            newer_tx.send("newer ran").unwrap();
        });
        assert_eq!(rx.recv_timeout(RECV).unwrap(), "older dropped");

        assert!(manager.complete_job(&blocker));
        assert_eq!(rx.recv_timeout(RECV).unwrap(), "newer ran");
        wait_until("newer job retired", || manager.in_flight_count(StreamId::A) == 1);
    }

    #[test]
    fn increment_request_id_while_a_job_runs_discards_its_completion() {
        let manager = AsyncJobManager::new();
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        manager.spawn(create_test_decode_job(StreamId::A, 1, 0), move || {
            started_tx.send(()).unwrap();
            gate_rx.recv().unwrap();
            done_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(RECV).unwrap();

        manager.increment_request_id(StreamId::A);
        assert_eq!(manager.in_flight_count(StreamId::A), 0, "cancel_all cleared tracking");
        // A job for the new request takes a slot while the stale one still runs.
        let fresh = create_test_decode_job(StreamId::A, 9, 1);
        manager.submit(fresh.clone());

        gate_tx.send(()).unwrap();
        done_rx.recv_timeout(RECV).unwrap();
        // The stale completion must not remove the fresh job.
        wait_until("stale thread finished", || Arc::strong_count(&manager.stream_queues) == 1);
        assert_eq!(manager.in_flight_count(StreamId::A), 1);
        assert!(manager.complete_job(&fresh));
    }

    #[test]
    fn concurrent_submitters_never_exceed_two_in_flight() {
        let manager = AsyncJobManager::new();
        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                let manager = manager.clone();
                let barrier = barrier.clone();
                let max_seen = max_seen.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for i in 0..200 {
                        let job = create_test_decode_job(StreamId::B, t * 1000 + i, 0);
                        manager.submit(job.clone());
                        max_seen.fetch_max(manager.in_flight_count(StreamId::B), Ordering::SeqCst);
                        manager.complete_job(&job);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(max_seen.load(Ordering::SeqCst) <= 2);
        assert_eq!(manager.in_flight_count(StreamId::A), 0, "stream A untouched");
    }

    #[test]
    fn concurrent_spawns_run_every_admitted_job_and_retire_them() {
        let manager = AsyncJobManager::new();
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let ran = Arc::new(StdMutex::new(Vec::new()));
        // Spawn in order and wait for each job's start before the next spawn, so no job is
        // ever replaced in the latest-wins queue and every one of them must run.
        for i in 0..20 {
            let (started_tx, started_rx) = mpsc::channel::<()>();
            let running = running.clone();
            let peak = peak.clone();
            let ran = ran.clone();
            manager.spawn(create_test_decode_job(StreamId::A, i, 0), move || {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                started_tx.send(()).unwrap();
                ran.lock().unwrap().push(i);
                running.fetch_sub(1, Ordering::SeqCst);
            });
            started_rx.recv_timeout(RECV).unwrap();
        }
        wait_until("all jobs retired", || !manager.has_pending_work(StreamId::A));
        let mut ran = ran.lock().unwrap().clone();
        ran.sort_unstable();
        assert_eq!(ran, (0..20).collect::<Vec<_>>());
        assert!(peak.load(Ordering::SeqCst) <= 2);
    }
}

#[cfg(test)]
mod audit_model_tests {
    //! Differential test: the tracking-only API (`submit`/`complete_job`/`scrub`/
    //! `cancel_all`/`increment_request_id`) against a plain reference model. Jobs are unique
    //! and always carry the current request id, which keeps the model clear of the defects
    //! pinned above (#1050).
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Op {
        Submit { decode: bool },
        Complete(usize),
        Scrub,
        CancelAll,
        Increment,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            4 => any::<bool>().prop_map(|decode| Op::Submit { decode }),
            3 => (0usize..4).prop_map(Op::Complete),
            1 => Just(Op::Scrub),
            1 => Just(Op::CancelAll),
            1 => Just(Op::Increment),
        ]
    }

    #[derive(Default)]
    struct Model {
        request_id: u64,
        in_flight: Vec<Job>,
        queued: Option<Job>,
    }

    proptest! {
        #[test]
        fn tracking_api_matches_reference_model(ops in prop::collection::vec(op(), 0..60)) {
            let manager = AsyncJobManager::new();
            let mut model = Model::default();
            let mut next = 0usize;
            for op in ops {
                match op {
                    Op::Submit { decode } => {
                        next += 1;
                        let job = if decode {
                            create_test_decode_job(StreamId::A, next, model.request_id)
                        } else {
                            Job::BuildPlotLOD {
                                stream_id: StreamId::A,
                                zoom_level: next as u32,
                                request_id: model.request_id,
                            }
                        };
                        manager.submit(job.clone());
                        if model.in_flight.len() < 2 {
                            model.in_flight.push(job);
                        } else {
                            model.queued = Some(job);
                        }
                    }
                    Op::Complete(i) => {
                        let Some(job) = model.in_flight.get(i).cloned() else { continue };
                        prop_assert!(manager.complete_job(&job));
                        model.in_flight.retain(|j| j != &job);
                        if model.in_flight.len() < 2 {
                            if let Some(q) = model.queued.take() {
                                model.in_flight.push(q);
                            }
                        }
                    }
                    Op::Scrub => {
                        manager.scrub(StreamId::A);
                        model.in_flight.retain(|j| !j.is_decode_convert());
                        if model.queued.as_ref().is_some_and(Job::is_decode_convert) {
                            model.queued = None;
                        }
                    }
                    Op::CancelAll => {
                        manager.cancel_all(StreamId::A);
                        model.in_flight.clear();
                        model.queued = None;
                    }
                    Op::Increment => {
                        model.request_id += 1;
                        prop_assert_eq!(manager.increment_request_id(StreamId::A), model.request_id);
                        model.in_flight.clear();
                        model.queued = None;
                    }
                }
                prop_assert_eq!(manager.in_flight_count(StreamId::A), model.in_flight.len());
                prop_assert_eq!(
                    manager.has_pending_work(StreamId::A),
                    !model.in_flight.is_empty() || model.queued.is_some()
                );
                prop_assert!(model.in_flight.len() <= 2);
                let queues = manager.stream_queues.lock().unwrap();
                prop_assert_eq!(&queues[0].in_flight, &model.in_flight);
                prop_assert_eq!(
                    queues[0].latest_work.as_ref().map(|(j, _)| j.clone()),
                    model.queued.clone()
                );
                prop_assert!(!queues[1].has_pending_work(), "stream B untouched");
            }
        }
    }
}
