//! The command line.
//!
//! The doc comments of the items here are the help texts that the program
//! prints.

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Args;
use clap::Parser;
use clap::Subcommand;
use ressikan_core::UserName;

/// A small self-hosted scrobble server that keeps exactly what your players
/// send.
#[derive(Debug, Parser)]
#[command(name = "ressikan", version)]
pub(crate) struct Cli
{
	/// The directory that holds the database file `ressikan.db`; it is
	/// created if it does not exist.
	#[arg(
		long,
		env = "RESSIKAN_DATA_DIR",
		default_value = "data",
		value_name = "DIRECTORY",
		global = true
	)]
	pub(crate) data_dir: PathBuf,

	#[command(subcommand)]
	pub(crate) command: Command,
}

/// What the program is asked to do.
#[derive(Debug, Subcommand)]
pub(crate) enum Command
{
	/// Run the server.
	Serve(ServeArguments),

	/// Manage users.
	#[command(subcommand)]
	User(UserCommand),

	/// Manage API tokens: what a player or a scrobbler presents to the server.
	#[command(subcommand)]
	Token(TokenCommand),

	/// Import listens and loved tracks from another service.
	#[command(subcommand)]
	Import(ImportCommand),

	/// Compare what is stored with the source it came from.
	#[command(subcommand)]
	Check(CheckCommand),

	/// Work with the stored requests of clients.
	#[command(subcommand)]
	Submissions(SubmissionsCommand),

	/// Work with the catalog: the artists, albums and tracks derived from
	/// the listens.
	#[command(subcommand)]
	Catalog(CatalogCommand),
}

/// The options of `serve`.
#[derive(Debug, Args)]
pub(crate) struct ServeArguments
{
	/// The address and the port to listen on.
	#[arg(
		long,
		env = "RESSIKAN_LISTEN",
		default_value = "127.0.0.1:4817",
		value_name = "ADDRESS:PORT"
	)]
	pub(crate) listen: SocketAddr,
}

/// The commands of `user`.
#[derive(Debug, Subcommand)]
pub(crate) enum UserCommand
{
	/// Create a user.
	Create
	{
		/// The name of the user: ASCII letters, digits, `_` and `-`.
		#[arg(value_parser = UserName::parse)]
		name: UserName,
	},
}

/// The commands of `token`.
#[derive(Debug, Subcommand)]
pub(crate) enum TokenCommand
{
	/// Create a token and print it. It is shown only this once.
	Create
	{
		/// The name of the user the token acts for.
		user: String,

		/// A label for the client that will use the token, for example the
		/// name of the player.
		client: String,
	},

	/// List all tokens, without the tokens themselves.
	List,

	/// Revoke a token: the client that uses it is refused from now on.
	Revoke
	{
		/// The id of the token, as `token list` shows it.
		id: i64,
	},
}

/// The commands of `import`.
#[derive(Debug, Subcommand)]
pub(crate) enum ImportCommand
{
	/// Import a raw dump of a Last.fm account: its history as listens and
	/// its loved tracks as loves. Importing the same dump again adds
	/// nothing.
	LastfmDump(LastfmDumpArguments),
}

/// The commands of `check`.
#[derive(Debug, Subcommand)]
pub(crate) enum CheckCommand
{
	/// Compare the history imported from a Last.fm dump with the tops of
	/// the same dump: how Last.fm itself counts the plays of every track,
	/// artist and album. Nothing is changed. The command fails if anything
	/// differs.
	LastfmDump(CheckLastfmDumpArguments),
}

/// The options of `check lastfm-dump`.
#[derive(Debug, Args)]
pub(crate) struct CheckLastfmDumpArguments
{
	#[command(flatten)]
	pub(crate) dump: LastfmDumpArguments,

	/// How many lines of every list of differences to print; 0 prints all
	/// of them.
	#[arg(long, value_name = "LINES", default_value_t = 20)]
	pub(crate) limit: usize,
}

/// The commands of `submissions`.
#[derive(Debug, Subcommand)]
pub(crate) enum SubmissionsCommand
{
	/// Read the listens out of the stored requests that were accepted but
	/// not read yet: those received by a version of the server that only
	/// kept the requests. Doing it again adds nothing.
	Parse,
}

/// The commands of `catalog`.
#[derive(Debug, Subcommand)]
pub(crate) enum CatalogCommand
{
	/// Empty the catalog and build it again from the listens and the loved
	/// tracks. The listens themselves are not changed. Without a change of
	/// the rules this must leave the catalog as it was, and the command
	/// says whether it did.
	Rebuild,
}

/// The options of the commands that read a Last.fm dump.
#[derive(Debug, Args)]
pub(crate) struct LastfmDumpArguments
{
	/// The directory of the dump: the answers of the Last.fm API saved page
	/// by page in `recent-tracks`, `loved-tracks` and so on.
	#[arg(value_name = "DIRECTORY")]
	pub(crate) directory: PathBuf,

	/// The name of the user the dump belongs to. It can be left out while
	/// there is only one user.
	#[arg(long, value_name = "NAME")]
	pub(crate) user: Option<String>,
}

#[cfg(test)]
mod tests
{
	use std::net::SocketAddr;
	use std::path::Path;
	use std::path::PathBuf;

	use clap::CommandFactory;
	use clap::Parser;

	use super::CatalogCommand;
	use super::CheckCommand;
	use super::Cli;
	use super::Command;
	use super::ImportCommand;
	use super::SubmissionsCommand;
	use super::TokenCommand;
	use super::UserCommand;

	#[test]
	fn the_definition_is_consistent()
	{
		Cli::command().debug_assert();
	}

	#[test]
	fn serve_has_defaults()
	{
		let arguments = Cli::try_parse_from(["ressikan", "serve"]).unwrap();

		assert_eq!(arguments.data_dir, PathBuf::from("data"));

		let Command::Serve(serve) = arguments.command
		else
		{
			panic!("serve was expected");
		};

		assert_eq!(
			serve.listen,
			"127.0.0.1:4817".parse::<SocketAddr>().unwrap()
		);
	}

	#[test]
	fn options_can_be_given_on_the_command_line()
	{
		let arguments = Cli::try_parse_from([
			"ressikan",
			"serve",
			"--listen",
			"0.0.0.0:8080",
			"--data-dir",
			"/var/lib/ressikan",
		])
		.unwrap();

		assert_eq!(arguments.data_dir, PathBuf::from("/var/lib/ressikan"));

		let Command::Serve(serve) = arguments.command
		else
		{
			panic!("serve was expected");
		};

		assert_eq!(serve.listen, "0.0.0.0:8080".parse::<SocketAddr>().unwrap());
	}

	#[test]
	fn the_data_directory_can_stand_before_the_command()
	{
		let arguments =
			Cli::try_parse_from(["ressikan", "--data-dir", "elsewhere", "token", "list"]).unwrap();

		assert_eq!(arguments.data_dir, PathBuf::from("elsewhere"));
		assert!(matches!(
			arguments.command,
			Command::Token(TokenCommand::List)
		));
	}

	#[test]
	fn user_and_token_commands_take_their_arguments()
	{
		let arguments = Cli::try_parse_from(["ressikan", "user", "create", "Mira"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::User(UserCommand::Create { name }) if name.as_str() == "Mira"
		));

		let arguments =
			Cli::try_parse_from(["ressikan", "token", "create", "mira", "kitchen radio"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::Token(TokenCommand::Create { user, client })
				if user == "mira" && client == "kitchen radio"
		));

		let arguments = Cli::try_parse_from(["ressikan", "token", "revoke", "3"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::Token(TokenCommand::Revoke {
				id: 3
			})
		));
	}

	#[test]
	fn the_import_of_a_dump_takes_a_directory_and_may_take_a_user()
	{
		let arguments =
			Cli::try_parse_from(["ressikan", "import", "lastfm-dump", "dumps/mira-fm"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::Import(ImportCommand::LastfmDump(dump))
				if dump.directory == Path::new("dumps/mira-fm") && dump.user.is_none()
		));

		let arguments = Cli::try_parse_from([
			"ressikan",
			"import",
			"lastfm-dump",
			"--user",
			"mira",
			"dumps/mira-fm",
		])
		.unwrap();

		assert!(matches!(
			arguments.command,
			Command::Import(ImportCommand::LastfmDump(dump)) if dump.user.as_deref() == Some("mira")
		));

		assert!(Cli::try_parse_from(["ressikan", "import", "lastfm-dump"]).is_err());
	}

	#[test]
	fn the_check_of_a_dump_takes_the_same_and_a_limit()
	{
		let arguments =
			Cli::try_parse_from(["ressikan", "check", "lastfm-dump", "dumps/mira-fm"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::Check(CheckCommand::LastfmDump(check))
				if check.dump.directory == Path::new("dumps/mira-fm")
					&& check.dump.user.is_none()
					&& check.limit == 20
		));

		let arguments = Cli::try_parse_from([
			"ressikan",
			"check",
			"lastfm-dump",
			"dumps/mira-fm",
			"--user",
			"mira",
			"--limit",
			"0",
		])
		.unwrap();

		assert!(matches!(
			arguments.command,
			Command::Check(CheckCommand::LastfmDump(check))
				if check.dump.user.as_deref() == Some("mira") && check.limit == 0
		));
	}

	#[test]
	fn stored_requests_can_be_parsed()
	{
		let arguments = Cli::try_parse_from(["ressikan", "submissions", "parse"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::Submissions(SubmissionsCommand::Parse)
		));
	}

	#[test]
	fn the_catalog_can_be_rebuilt()
	{
		let arguments = Cli::try_parse_from(["ressikan", "catalog", "rebuild"]).unwrap();

		assert!(matches!(
			arguments.command,
			Command::Catalog(CatalogCommand::Rebuild)
		));
	}

	#[test]
	fn an_invalid_user_name_or_address_is_refused_at_once()
	{
		assert!(Cli::try_parse_from(["ressikan", "user", "create", "mira k"]).is_err());
		assert!(Cli::try_parse_from(["ressikan", "serve", "--listen", "localhost"]).is_err());
		assert!(Cli::try_parse_from(["ressikan", "token", "revoke", "first"]).is_err());
		assert!(Cli::try_parse_from(["ressikan"]).is_err());
	}
}
