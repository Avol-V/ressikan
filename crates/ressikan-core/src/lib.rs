//! The core of the Ressikan scrobble server: the data model and the SQLite
//! storage.
//!
//! Nothing in this crate knows about HTTP. The `ressikan` binary crate turns
//! requests into calls of this library, and the tests call it directly.
//!
//! The storage is synchronous. [`Database`] is the single entry point: it
//! owns the connection, and everything that is read or written goes through
//! its methods, which are grouped by subject in the modules of this crate.

mod database;
mod error;
mod hex;
mod migrations;
mod row_id;
mod submissions;
#[cfg(test)]
mod testing;
mod timestamp;
mod tokens;
mod users;

pub use database::Database;
pub use database::DatabaseSettings;
pub use error::StorageError;
pub use submissions::ListenType;
pub use submissions::NewSubmission;
pub use submissions::Protocol;
pub use submissions::Submission;
pub use submissions::SubmissionId;
pub use submissions::SubmissionOutcome;
pub use submissions::SubmissionSummary;
pub use timestamp::Timestamp;
pub use tokens::ApiToken;
pub use tokens::Authentication;
pub use tokens::CreatedToken;
pub use tokens::TokenId;
pub use tokens::TokenSecret;
pub use users::CreateUserError;
pub use users::User;
pub use users::UserId;
pub use users::UserName;
pub use users::UserNameError;
