//! Telegram notifications: message formatting, the Bot API client and the send queue.

mod format;
mod telegram;
mod worker;

pub use format::TelegramPolicy;
pub use outlook_store::TelegramConfig;
pub use telegram::{TelegramClient, TelegramOutcome, is_bot_token};
pub use worker::{NotifyWorker, Step};
