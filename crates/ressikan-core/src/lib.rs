//! The core of the Ressikan scrobble server: the data model and the SQLite
//! storage.
//!
//! Nothing in this crate knows about HTTP. The `ressikan` binary crate turns
//! requests into calls of this library, and the tests call it directly.
//!
//! The storage is synchronous. [`Database`] is the single entry point: it
//! owns the connection, and everything that is read or written goes through
//! its methods, which are grouped by subject in the modules of this crate.
//!
//! The data lies in three layers, each derived from the one before:
//!
//! 1. raw submissions: every request that carried data, byte for byte;
//! 2. facts: listens and ratings, with the names and the ids as they were
//!    sent;
//! 3. the catalog: artists, albums and tracks, derived from the facts by
//!    the key of a name ([`NameKey`]) and built again when the rules change.

mod catalog;
mod catalog_rebuild;
mod database;
mod error;
mod feedback;
mod hex;
mod import_runs;
mod lastfm_dump;
mod listenbrainz;
mod listens;
mod migrations;
mod msid;
mod name_key;
mod row_id;
mod submissions;
#[cfg(test)]
mod testing;
mod timestamp;
mod tokens;
mod users;

pub use catalog::Album;
pub use catalog::AlbumId;
pub use catalog::Artist;
pub use catalog::ArtistId;
pub use catalog::CatalogSize;
pub use catalog::MbidSource;
pub use catalog::Track;
pub use catalog::TrackId;
pub use catalog::TrackRecording;
pub use catalog_rebuild::CatalogChange;
pub use catalog_rebuild::CatalogRebuildReport;
pub use database::Database;
pub use database::DatabaseSettings;
pub use error::StorageError;
pub use feedback::Feedback;
pub use feedback::FeedbackId;
pub use feedback::Score;
pub use import_runs::ImportRun;
pub use import_runs::ImportRunId;
pub use import_runs::ImportSource;
pub use import_runs::ImportTally;
pub use lastfm_dump::CountDifference;
pub use lastfm_dump::Counted;
pub use lastfm_dump::JoinedRows;
pub use lastfm_dump::LastfmCheckReport;
pub use lastfm_dump::LastfmDumpError;
pub use lastfm_dump::LastfmImportReport;
pub use lastfm_dump::LovedComparison;
pub use lastfm_dump::Respelled;
pub use lastfm_dump::TopComparison;
pub use listenbrainz::ListenSubmission;
pub use listenbrainz::MAXIMUM_LISTENS;
pub use listenbrainz::PendingSubmissionsReport;
pub use listenbrainz::ReceivedListens;
pub use listenbrainz::SUBMIT_LISTENS_METHOD;
pub use listenbrainz::StoredListens;
pub use listenbrainz::UnreadableSubmission;
pub use listenbrainz::parse_submit_listens;
pub use listens::Listen;
pub use listens::ListenFacts;
pub use listens::ListenId;
pub use listens::ListenTally;
pub use msid::recording_msid;
pub use name_key::NameKey;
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
