//! The administrative commands: users and tokens here, the commands that
//! work on the data in the modules below.
//!
//! Each command writes its result to the given output, which is the standard
//! output of the program; the tests give a buffer instead.

pub(crate) mod catalog;
pub(crate) mod lastfm_dump;
pub(crate) mod submissions;

use std::io::Write;

use ressikan_core::ApiToken;
use ressikan_core::CreateUserError;
use ressikan_core::Database;
use ressikan_core::Timestamp;
use ressikan_core::TokenId;
use ressikan_core::User;
use ressikan_core::UserName;

use crate::error::AppError;

/// The titles of the columns of [`list_tokens`].
const TOKEN_COLUMNS: [&str; 7] = [
	"ID",
	"USER",
	"CLIENT",
	"TOKEN",
	"CREATED",
	"LAST USED",
	"REVOKED",
];

/// What stands in a column for a time that has not come.
const NO_TIME: &str = "-";

/// `user create`: creates a user.
pub(crate) fn create_user(
	database: &Database,
	name: &UserName,
	output: &mut dyn Write,
) -> Result<(), AppError>
{
	let user = database
		.create_user(name, Timestamp::now())
		.map_err(|error| match error
		{
			CreateUserError::NameTaken => AppError::UserExists(name.to_string()),
			CreateUserError::Storage(error) => AppError::Storage(error),
		})?;

	writeln!(output, "Created user {} (id {}).", user.name, user.id)?;

	Ok(())
}

/// `token create`: creates a token for a client of a user and prints it.
///
/// The token is the only thing printed to the output, so that a script can
/// capture it; the explanation goes to the log.
pub(crate) fn create_token(
	database: &Database,
	user_name: &str,
	client_name: &str,
	output: &mut dyn Write,
) -> Result<(), AppError>
{
	let client_name = client_name.trim();

	if client_name.is_empty()
	{
		return Err(AppError::EmptyClientName);
	}

	let user = database
		.find_user(user_name)?
		.ok_or_else(|| AppError::UnknownUser(user_name.to_owned()))?;
	let created = database.create_token(user.id, client_name, Timestamp::now())?;

	tracing::info!(
		id = %created.token.id,
		user = created.token.user_name,
		client = created.token.client_name,
		"created a token; it is printed once and cannot be shown again",
	);

	writeln!(output, "{}", created.secret.expose())?;

	Ok(())
}

/// `token list`: prints all tokens as a table.
pub(crate) fn list_tokens(database: &Database, output: &mut dyn Write) -> Result<(), AppError>
{
	let rows: Vec<[String; 7]> = database.list_tokens()?.iter().map(describe_token).collect();

	let mut widths = TOKEN_COLUMNS.map(|title| title.chars().count());

	for row in &rows
	{
		for (width, cell) in widths.iter_mut().zip(row)
		{
			*width = (*width).max(cell.chars().count());
		}
	}

	write_row(output, &TOKEN_COLUMNS, &widths)?;

	for row in &rows
	{
		write_row(output, row, &widths)?;
	}

	Ok(())
}

/// `token revoke`: revokes a token.
pub(crate) fn revoke_token(
	database: &Database,
	id: i64,
	output: &mut dyn Write,
) -> Result<(), AppError>
{
	if !database.revoke_token(TokenId::new(id), Timestamp::now())?
	{
		return Err(AppError::NoActiveToken(id));
	}

	writeln!(output, "Revoked token {id}.")?;

	Ok(())
}

/// The user that a command works for: the named one, or the only one there
/// is if none is named.
pub(crate) fn choose_user(database: &Database, name: Option<&str>) -> Result<User, AppError>
{
	if let Some(name) = name
	{
		return database
			.find_user(name)?
			.ok_or_else(|| AppError::UnknownUser(name.to_owned()));
	}

	let mut users = database.users()?;

	match users.len()
	{
		0 => Err(AppError::NoUsers),
		1 => Ok(users.remove(0)),
		_ => Err(AppError::UserNotNamed),
	}
}

/// The cells of a token in the order of [`TOKEN_COLUMNS`].
fn describe_token(token: &ApiToken) -> [String; 7]
{
	let time =
		|time: Option<Timestamp>| time.map_or_else(|| NO_TIME.to_owned(), Timestamp::to_rfc3339);

	[
		token.id.to_string(),
		token.user_name.clone(),
		token.client_name.clone(),
		// Only the stored beginning of the token is known.
		format!("{}…", token.prefix),
		token.created_at.to_rfc3339(),
		time(token.last_used_at),
		time(token.revoked_at),
	]
}

/// Writes one line of a table: the cells padded to the widths of their
/// columns and separated by two spaces.
fn write_row<Cell: AsRef<str>>(
	output: &mut dyn Write,
	cells: &[Cell],
	widths: &[usize],
) -> Result<(), AppError>
{
	let mut line = String::new();

	for (cell, &width) in cells.iter().zip(widths)
	{
		let cell = cell.as_ref();

		line.push_str(cell);
		line.extend(std::iter::repeat_n(' ', width - cell.chars().count() + 2));
	}

	writeln!(output, "{}", line.trim_end())?;

	Ok(())
}

#[cfg(test)]
mod tests
{
	use ressikan_core::Database;
	use ressikan_core::Timestamp;
	use ressikan_core::UserName;
	use tempfile::TempDir;

	use super::create_token;
	use super::create_user;
	use super::list_tokens;
	use super::revoke_token;
	use crate::error::AppError;

	/// A database in a temporary directory with the user `Mira`.
	fn database_with_user() -> (TempDir, Database)
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join("ressikan.db")).unwrap();

		create_user(
			&database,
			&UserName::parse("Mira").unwrap(),
			&mut Vec::new(),
		)
		.unwrap();

		(directory, database)
	}

	/// Runs a command and returns what it printed.
	fn printed(command: impl FnOnce(&mut Vec<u8>) -> Result<(), AppError>) -> String
	{
		let mut output = Vec::new();

		command(&mut output).unwrap();

		String::from_utf8(output).unwrap()
	}

	#[test]
	fn a_user_is_created_once()
	{
		let directory = tempfile::tempdir().unwrap();
		let database = Database::open(&directory.path().join("ressikan.db")).unwrap();
		let name = UserName::parse("Mira").unwrap();

		assert_eq!(
			printed(|output| create_user(&database, &name, output)),
			"Created user Mira (id 1).\n"
		);
		assert!(matches!(
			create_user(&database, &UserName::parse("mira").unwrap(), &mut Vec::new()),
			Err(AppError::UserExists(name)) if name == "mira"
		));
	}

	#[test]
	fn a_created_token_is_printed_alone_and_works()
	{
		let (_directory, database) = database_with_user();

		// The user is found whatever the case of the name.
		let output = printed(|output| create_token(&database, "mira", " kitchen radio ", output));
		let token = output.strip_suffix('\n').unwrap();

		assert_eq!(token.len(), 36);
		assert!(!token.contains(char::is_whitespace));

		let authentication = database
			.authenticate(token, Timestamp::now())
			.unwrap()
			.unwrap();

		assert_eq!(authentication.user_name, "Mira");
		assert_eq!(
			database.list_tokens().unwrap()[0].client_name,
			"kitchen radio"
		);
	}

	#[test]
	fn a_token_needs_a_known_user_and_a_label()
	{
		let (_directory, database) = database_with_user();

		assert!(matches!(
			create_token(&database, "oleg", "player", &mut Vec::new()),
			Err(AppError::UnknownUser(name)) if name == "oleg"
		));
		assert!(matches!(
			create_token(&database, "mira", "  ", &mut Vec::new()),
			Err(AppError::EmptyClientName)
		));
		assert!(database.list_tokens().unwrap().is_empty());
	}

	#[test]
	fn the_list_shows_tokens_without_their_values()
	{
		let (_directory, database) = database_with_user();

		assert_eq!(
			printed(|output| list_tokens(&database, output)),
			"ID  USER  CLIENT  TOKEN  CREATED  LAST USED  REVOKED\n"
		);

		let first = printed(|output| create_token(&database, "mira", "kitchen radio", output));
		let second = printed(|output| create_token(&database, "mira", "phone", output));

		database
			.authenticate(first.trim_end(), Timestamp::from_seconds(1_796_028_004))
			.unwrap();
		revoke_token(&database, 2, &mut Vec::new()).unwrap();

		let listing = printed(|output| list_tokens(&database, output));
		let lines: Vec<&str> = listing.lines().collect();

		assert_eq!(lines.len(), 3);
		assert!(lines[0].starts_with("ID  USER  CLIENT         TOKEN      CREATED"));
		assert!(lines[1].starts_with(&format!("1   Mira  kitchen radio  {}…  ", &first[..8])));
		assert!(lines[1].contains("  2026-11-30T08:40:04Z  -"));
		assert!(lines[2].starts_with(&format!("2   Mira  phone          {}…  ", &second[..8])));
		assert!(!lines[2].ends_with('-'));
		assert!(!listing.contains(first.trim_end()));
		assert!(!listing.contains(second.trim_end()));
	}

	#[test]
	fn a_token_is_revoked_once()
	{
		let (_directory, database) = database_with_user();
		let token = printed(|output| create_token(&database, "mira", "phone", output));

		assert_eq!(
			printed(|output| revoke_token(&database, 1, output)),
			"Revoked token 1.\n"
		);
		assert_eq!(
			database
				.authenticate(token.trim_end(), Timestamp::now())
				.unwrap(),
			None
		);
		assert!(matches!(
			revoke_token(&database, 1, &mut Vec::new()),
			Err(AppError::NoActiveToken(1))
		));
		assert!(matches!(
			revoke_token(&database, 7, &mut Vec::new()),
			Err(AppError::NoActiveToken(7))
		));
	}
}
