//! The `ressikan` binary: the HTTP server and the command line of the
//! Ressikan scrobble server.
//!
//! `ressikan serve` runs the server. The other commands (`user`, `token`,
//! `import`, `check`, `submissions`, `catalog`) work on the same database
//! file and can be run next to a running server.

mod cli;
mod commands;
mod error;
mod http;
mod logging;
mod server;

use std::io;
use std::path::Path;
use std::process::ExitCode;

use clap::Parser;
use ressikan_core::Database;

use crate::cli::CatalogCommand;
use crate::cli::CheckCommand;
use crate::cli::Cli;
use crate::cli::Command;
use crate::cli::ImportCommand;
use crate::cli::SubmissionsCommand;
use crate::cli::TokenCommand;
use crate::cli::UserCommand;
use crate::error::AppError;

/// The name of the database file inside the data directory.
const DATABASE_FILE_NAME: &str = "ressikan.db";

fn main() -> ExitCode
{
	let arguments = Cli::parse();

	logging::init();

	match run(arguments)
	{
		Ok(()) => ExitCode::SUCCESS,
		Err(error) =>
		{
			eprintln!("error: {error}");

			ExitCode::FAILURE
		},
	}
}

/// Opens the database and runs the command.
fn run(arguments: Cli) -> Result<(), AppError>
{
	let database = open_database(&arguments.data_dir)?;
	let mut output = io::stdout().lock();

	match arguments.command
	{
		Command::Serve(serve) => server::run(database, serve.listen),
		Command::User(UserCommand::Create {
			name,
		}) => commands::create_user(&database, &name, &mut output),
		Command::Token(TokenCommand::Create {
			user,
			client,
		}) => commands::create_token(&database, &user, &client, &mut output),
		Command::Token(TokenCommand::List) => commands::list_tokens(&database, &mut output),
		Command::Token(TokenCommand::Revoke {
			id,
		}) => commands::revoke_token(&database, id, &mut output),
		Command::Import(ImportCommand::LastfmDump(dump)) => commands::lastfm_dump::import(
			&database,
			dump.user.as_deref(),
			&dump.directory,
			&mut output,
		),
		Command::Catalog(CatalogCommand::Rebuild) =>
		{
			commands::catalog::rebuild(&database, &mut output)
		},
		Command::Submissions(SubmissionsCommand::Parse) =>
		{
			commands::submissions::parse(&database, &mut output)
		},
		Command::Check(CheckCommand::LastfmDump(check)) => commands::lastfm_dump::check(
			&database,
			check.dump.user.as_deref(),
			&check.dump.directory,
			check.limit,
			&mut output,
		),
	}
}

/// Opens the database file in the data directory; the directory and the
/// file are created if they do not exist.
fn open_database(data_directory: &Path) -> Result<Database, AppError>
{
	std::fs::create_dir_all(data_directory).map_err(|source| AppError::DataDirectory {
		path: data_directory.to_owned(),
		source,
	})?;

	let path = data_directory.join(DATABASE_FILE_NAME);

	Database::open(&path).map_err(|source| AppError::OpenDatabase {
		path,
		source,
	})
}
