//! What the handlers share.

use std::sync::Arc;

use ressikan_core::Database;
use ressikan_core::StorageError;
use tokio::task::JoinError;

/// The shared state of the handlers: the storage.
#[derive(Debug, Clone)]
pub(crate) struct AppState
{
	database: Arc<Database>,
}

/// Why an operation on the storage gave no result.
#[derive(Debug, thiserror::Error)]
pub(crate) enum StorageFailure
{
	/// The storage reported an error.
	#[error(transparent)]
	Storage(#[from] StorageError),

	/// The operation panicked or was cancelled with the runtime.
	#[error("the storage operation did not finish: {0}")]
	Task(#[from] JoinError),
}

impl AppState
{
	/// Wraps an open database.
	pub(crate) fn new(database: Database) -> Self
	{
		Self {
			database: Arc::new(database),
		}
	}

	/// The database, for the tests to look into it.
	#[cfg(test)]
	pub(crate) fn database(&self) -> &Database
	{
		&self.database
	}

	/// Runs an operation on the storage and waits for its result.
	///
	/// The storage blocks, so the operation runs on a blocking thread and
	/// the async thread stays free for other requests.
	pub(crate) async fn storage<Value, Operation>(
		&self,
		operation: Operation,
	) -> Result<Value, StorageFailure>
	where
		Operation: FnOnce(&Database) -> Result<Value, StorageError> + Send + 'static,
		Value: Send + 'static,
	{
		let database = Arc::clone(&self.database);
		let value = tokio::task::spawn_blocking(move || operation(&database)).await??;

		Ok(value)
	}
}
