//! `ressikan serve`: the lifetime of the server.

use std::net::SocketAddr;

use ressikan_core::Database;
use tokio::net::TcpListener;

use crate::error::AppError;
use crate::http;
use crate::http::AppState;

/// Runs the server until it is asked to stop.
pub(crate) fn run(database: Database, address: SocketAddr) -> Result<(), AppError>
{
	// One thread runs all the async code. The storage blocks, so it works on
	// the pool of blocking threads of the runtime.
	let runtime = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
		.map_err(AppError::Runtime)?;

	runtime.block_on(serve(database, address))
}

/// Listens on the address and answers requests until a stop signal comes;
/// requests that are being answered at that moment are finished.
async fn serve(database: Database, address: SocketAddr) -> Result<(), AppError>
{
	report_database(&database)?;

	let listener = TcpListener::bind(address)
		.await
		.map_err(|source| AppError::Listen {
			address,
			source,
		})?;

	tracing::info!(
		version = env!("CARGO_PKG_VERSION"),
		address = %listener.local_addr().unwrap_or(address),
		"ressikan is listening",
	);

	axum::serve(listener, http::router(AppState::new(database)))
		.with_graceful_shutdown(stop_signal())
		.await
		.map_err(AppError::Server)?;

	tracing::info!("ressikan has stopped");

	Ok(())
}

/// Writes to the log how the database is set up.
fn report_database(database: &Database) -> Result<(), AppError>
{
	let settings = database.settings()?;

	tracing::info!(
		schema_version = database.schema_version()?,
		journal_mode = settings.journal_mode,
		synchronous = settings.synchronous,
		"the database is open",
	);

	if settings.journal_mode != "wal"
	{
		tracing::warn!(
			journal_mode = settings.journal_mode,
			"the file system of the data directory does not allow a write-ahead log; the database \
			 is as safe without it, but slower",
		);
	}

	Ok(())
}

/// Completes when the process is asked to stop: Ctrl+C in a terminal, or
/// SIGTERM, which is what `docker stop` sends.
async fn stop_signal()
{
	let interrupt = async {
		if let Err(error) = tokio::signal::ctrl_c().await
		{
			tracing::error!(%error, "cannot wait for Ctrl+C");
			std::future::pending::<()>().await;
		}
	};

	#[cfg(unix)]
	let terminate = async {
		match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
		{
			Ok(mut signal) =>
			{
				signal.recv().await;
			},
			Err(error) =>
			{
				tracing::error!(%error, "cannot wait for SIGTERM");
				std::future::pending::<()>().await;
			},
		}
	};

	#[cfg(not(unix))]
	let terminate = std::future::pending::<()>();

	tokio::select! {
		() = interrupt => tracing::info!("stopping on Ctrl+C"),
		() = terminate => tracing::info!("stopping on SIGTERM"),
	}
}
