//! Generated, exhaustive wire-kind enums for Codex, Claude Code, and Pi,
//! produced from `src-tauri/tests/fixtures/harness-contracts` by
//! `scripts/harness-wire/codegen.mjs`.
//!
//! Bindings and contract gates match these enums without wildcard `_ =>` arms
//! so any newly added upstream notification, item, subtype, or event becomes a
//! compile-time Rust error when contracts are refreshed.

macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $($variant:ident => $wire:literal),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $($variant,)*
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub fn parse(wire: &str) -> Option<Self> {
                match wire {
                    $($wire => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)*
                }
            }
        }
    };
}

pub mod claude;
pub mod codex;
pub mod pi;

/// Explicit classification for how Sage handles an upstream wire kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireDisposition {
    /// Translated into durable items, state transitions, notices, or requests.
    Projected,
    /// Validated or observed on the wire, then intentionally absorbed without
    /// rendering a user-facing row.
    Absorbed(AbsorbReason),
    /// Explicitly rejected with a protocol error (for example an unsupported
    /// server request method).
    Rejected,
}

/// Documented reason an upstream wire kind is absorbed rather than projected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbsorbReason {
    /// Echoed user prompt or transport keep-alive already owned by Sage.
    TransportOrEcho,
    /// Raw internal model reasoning or telemetry never displayed in transcripts.
    InternalTelemetry,
    /// Sub-feature not yet surfaced in Sage's workbench UI (tracked in parity audit).
    UnimplementedFeature,
    /// Handled through a sibling frame (for example `item/completed` or `assistant`).
    CoveredBySiblingFrame,
}
