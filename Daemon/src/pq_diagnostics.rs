//! A single safe diagnostic from the pinned PQ implementation. Never forwards
//! arbitrary library messages, fields, endpoints or key material to a logger.
use std::fmt::{self, Write};
use tracing::{
    field::{Field, Visit},
    span::{Attributes, Id, Record},
    subscriber::Interest,
    Event, Level, Metadata, Subscriber,
};

const REKEY_MESSAGE: &str = "Successful PQ REKEY";
const SAFE_LINE: &str = "Northstar PQ diagnostic: rekey completed";

pub fn install() -> Result<(), tracing::subscriber::SetGlobalDefaultError> {
    tracing::subscriber::set_global_default(RekeySubscriber {
        completed: || eprintln!("{SAFE_LINE}"),
    })
}

struct RekeySubscriber<F> {
    // This callback receives no library data. Production emits only SAFE_LINE.
    completed: F,
}

impl<F: Fn() + Send + Sync + 'static> Subscriber for RekeySubscriber<F> {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event()
            && metadata.target() == "telio_pq::conn"
            && *metadata.level() == Level::DEBUG
            && metadata.fields().len() == 1
            && metadata.fields().field("message").is_some()
    }

    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if self.enabled(metadata) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::DEBUG)
    }

    fn event(&self, event: &Event<'_>) {
        if !self.enabled(event.metadata()) {
            return;
        }
        let mut message = MessageVisitor::default();
        event.record(&mut message);
        if message.accepted {
            (self.completed)();
        }
    }

    // Spans are never enabled and contain no diagnostic we need.
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[derive(Default)]
struct MessageVisitor {
    accepted: bool,
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() != "message" {
            self.accepted = false;
            return;
        }
        let mut matcher = ExactMessage::default();
        self.accepted = write!(&mut matcher, "{value:?}").is_ok() && matcher.complete();
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.accepted = field.name() == "message" && value == REKEY_MESSAGE;
    }
}

/// Compare formatted chunks directly with the constant. No message buffer is
/// allocated, and standard formatters stop at the first mismatch or overflow.
#[derive(Default)]
struct ExactMessage {
    offset: usize,
    rejected: bool,
}

impl ExactMessage {
    fn complete(&self) -> bool {
        !self.rejected && self.offset == REKEY_MESSAGE.len()
    }
}

impl Write for ExactMessage {
    fn write_str(&mut self, chunk: &str) -> fmt::Result {
        let remaining = &REKEY_MESSAGE.as_bytes()[self.offset..];
        if self.rejected || !remaining.starts_with(chunk.as_bytes()) {
            self.rejected = true;
            return Err(fmt::Error);
        }
        self.offset += chunk.len();
        Ok(())
    }
}

#[cfg(test)]
#[path = "pq_diagnostics_tests.rs"]
mod tests;
