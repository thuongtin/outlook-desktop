#[cfg(test)]
mod history_tests;
pub mod limiter;
pub mod rule_worker;
pub mod scheduler;
pub mod send_service;
pub mod sync;
mod sync_junk;

pub use limiter::{ConcurrencyLimiter, ConcurrencyPermit};
pub use rule_worker::{BodyLoader, MatchedMail, NotificationPolicy, RuleWorker};
pub use scheduler::{MailScheduler, SchedulerEvent, ServerSearchOutcome};
pub use send_service::{MailSenders, SendError, SendService};
pub use sync::{AccountSyncEngine, SyncBackends};
