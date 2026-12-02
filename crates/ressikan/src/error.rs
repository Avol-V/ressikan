//! The errors that end a command.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;

use ressikan_core::LastfmDumpError;
use ressikan_core::StorageError;

/// Why a command of the program failed. The text is printed for the person
/// who ran the command.
#[derive(Debug, thiserror::Error)]
pub(crate) enum AppError
{
	/// The data directory does not exist and cannot be created.
	#[error("cannot create the data directory {}: {source}", path.display())]
	DataDirectory
	{
		/// The directory.
		path: PathBuf,
		/// What the system reported.
		source: io::Error,
	},

	/// The database file cannot be opened or brought up to date.
	#[error("cannot open the database {}: {source}", path.display())]
	OpenDatabase
	{
		/// The database file.
		path: PathBuf,
		/// What the storage reported.
		source: StorageError,
	},

	/// The storage failed in the middle of a command.
	#[error(transparent)]
	Storage(#[from] StorageError),

	/// A user with this name exists already.
	#[error("a user named {0} exists already (names differing only in case are the same)")]
	UserExists(String),

	/// There is no user with this name.
	#[error("there is no user named {0}")]
	UnknownUser(String),

	/// A command works for one user, and there is none yet.
	#[error("there are no users yet; create one with `ressikan user create <NAME>`")]
	NoUsers,

	/// A command works for one user, there are several, and none is named.
	#[error("there are several users; name one with `--user <NAME>`")]
	UserNotNamed,

	/// A Last.fm dump cannot be read, or is not whole.
	#[error(transparent)]
	LastfmDump(#[from] LastfmDumpError),

	/// What was imported from a Last.fm dump is not what the dump says.
	#[error("the imported history differs from the dump; the lists above say where")]
	DumpDiffers,

	/// Stored requests that were answered as accepted cannot be read.
	#[error(
		"{0} stored requests were accepted and cannot be read; they are left as they are, see \
		 the list above"
	)]
	UnreadableSubmissions(usize),

	/// The label of a client is empty.
	#[error("the label of the client must not be empty")]
	EmptyClientName,

	/// There is no token with this id, or it is revoked already.
	#[error("there is no active token with id {0}")]
	NoActiveToken(i64),

	/// The result of a command cannot be printed.
	#[error("cannot write the output: {0}")]
	Output(#[from] io::Error),

	/// The async runtime of the server cannot be started.
	#[error("cannot start the server runtime: {0}")]
	Runtime(io::Error),

	/// The address is taken or not allowed.
	#[error("cannot listen on {address}: {source}")]
	Listen
	{
		/// The address the server was asked to listen on.
		address: SocketAddr,
		/// What the system reported.
		source: io::Error,
	},

	/// The server stopped because of an error.
	#[error("the server failed: {0}")]
	Server(io::Error),
}
