//! The `DiagnosticAdded` events indexing reports.

use bitvue_engine::event::{Category, Diagnostic, Severity};
use bitvue_engine::{Event, StreamId};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DIAGNOSTIC_ID: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One diagnostic, with a new id and the current time; the three kinds below fill in the rest.
fn diagnostic(
    stream: StreamId,
    severity: Severity,
    category: Category,
    offset_bytes: u64,
    frame_index: Option<usize>,
    impact_score: u8,
    message: String,
) -> Event {
    Event::DiagnosticAdded {
        diagnostic: Diagnostic {
            id: NEXT_DIAGNOSTIC_ID.fetch_add(1, Ordering::Relaxed),
            severity,
            stream_id: stream,
            message,
            category,
            offset_bytes,
            timestamp_ms: now_ms(),
            frame_index,
            count: 1,
            impact_score,
        },
    }
}

/// A problem that stops the whole request (Error, container category).
pub(crate) fn diagnostic_event(stream: StreamId, message: String) -> Event {
    diagnostic(
        stream,
        Severity::Error,
        Category::Container,
        0,
        None,
        60,
        message,
    )
}

/// A real per-frame parse issue found inside [`crate::ivf_av1::index_ivf_av1`] (Warn, not Error
/// -- indexing still produces a usable, if partial, result for this frame, unlike the
/// whole-request-fatal cases [`diagnostic_event`] covers).
pub(crate) fn frame_parse_diagnostic(
    stream: StreamId,
    frame_index: usize,
    message: String,
) -> Event {
    diagnostic(
        stream,
        Severity::Warn,
        Category::Bitstream,
        0,
        Some(frame_index),
        30,
        message,
    )
}

/// A container problem that does not stop indexing (Warn, at `offset_bytes`): the units before
/// it are still listed.
pub(crate) fn container_warning(stream: StreamId, offset_bytes: u64, message: String) -> Event {
    diagnostic(
        stream,
        Severity::Warn,
        Category::Container,
        offset_bytes,
        None,
        30,
        message,
    )
}

/// A per-frame parse issue at a known byte offset (Warn, bitstream category): the frame is still
/// listed, with what could be read of it.
pub(crate) fn frame_parse_diagnostic_at(
    stream: StreamId,
    frame_index: usize,
    offset_bytes: u64,
    message: String,
) -> Event {
    diagnostic(
        stream,
        Severity::Warn,
        Category::Bitstream,
        offset_bytes,
        Some(frame_index),
        30,
        message,
    )
}
