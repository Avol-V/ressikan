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

#[cfg(test)]
mod tests
{
	use std::net::SocketAddr;
	use std::path::PathBuf;

	use clap::CommandFactory;
	use clap::Parser;

	use super::Cli;
	use super::Command;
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
	fn an_invalid_user_name_or_address_is_refused_at_once()
	{
		assert!(Cli::try_parse_from(["ressikan", "user", "create", "mira k"]).is_err());
		assert!(Cli::try_parse_from(["ressikan", "serve", "--listen", "localhost"]).is_err());
		assert!(Cli::try_parse_from(["ressikan", "token", "revoke", "first"]).is_err());
		assert!(Cli::try_parse_from(["ressikan"]).is_err());
	}
}
