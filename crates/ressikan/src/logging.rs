//! The log of the program.

use tracing::Level;
use tracing_subscriber::EnvFilter;

/// The environment variable with the filter of the log, in the syntax of
/// `tracing`: `debug`, `ressikan=debug,info` and so on.
const FILTER_VARIABLE: &str = "RESSIKAN_LOG";

/// Starts writing the log to the standard error stream.
///
/// The level is `info` unless [`FILTER_VARIABLE`] says otherwise. A part of
/// the filter that cannot be understood is reported and skipped.
pub(crate) fn init()
{
	let filter = EnvFilter::builder()
		.with_default_directive(Level::INFO.into())
		.with_env_var(FILTER_VARIABLE)
		.from_env_lossy();

	tracing_subscriber::fmt()
		.with_env_filter(filter)
		.with_writer(std::io::stderr)
		.init();
}
