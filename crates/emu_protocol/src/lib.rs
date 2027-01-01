//! Zero-runtime shared protocol and schema definitions for the `emu` coding agent harness
//! and its first-party integration with TermEmu.
//!
//! This crate intentionally contains **no** async runtime (`tokio`/`smol`), HTTP client,
//! or UI dependencies so both `term_core`/`term_app` (GPUI + `smol`) and `emu_*` (`tokio`)
//! share one canonical wire contract.

pub mod acp;
pub mod config_schema;
pub mod emu_ext;
pub mod termemu_ipc;
pub mod usage;

/// Standard Agent Client Protocol version supported by `emu`.
pub const ACP_PROTOCOL_VERSION: u32 = 1;

/// First-party `_emu/*` extension protocol version negotiated via `initialize._meta.emu_protocol`.
pub const EMU_PROTOCOL_VERSION: u32 = 1;
