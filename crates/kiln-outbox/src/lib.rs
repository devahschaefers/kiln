//! Kiln's durable intent queue ("outbox"), generalised from Flint's.
//!
//! Every user intent is written to SQLite first and run later, with backoff,
//! by a loop the app's [`Executor`] drives. Transient failures keep an op
//! pending (deferred by [`Backoff`]); permanent ones park it until the user
//! retries or discards.
//!
//! - [`Table`] ([`sql`]): the ops table's DDL, which the app embeds in its
//!   own schema, and the statements the queue runs (enqueue, list, mark
//!   running, defer, fail, retry, discard, reset running at startup).
//! - [`Executor`]: the app's op type, its store calls, how an op runs, which
//!   errors are transient, and how a non-idempotent op recovers after a
//!   crash.
//! - [`Lane`]: per scope, one strict FIFO lane (a deferred head blocks it)
//!   or independent ops.
//! - [`Driver`], [`start`], [`drain`], [`recover_interrupted`]: the loop.
//!   Interrupted ops are recovered before the first drain; then it drains on
//!   every [`Driver::kick`] (now, or after an undo window) and every poll.
//!   A drain asked for while one runs becomes a kick when it ends.
//!
//! kiln-sqlite stays free of tokio: the loop lives here.

pub mod sql;
mod worker;

pub use sql::{Op, State, Table};
pub use worker::{drain, recover_interrupted, start, Backoff, Driver, Executor, Lane, View};
