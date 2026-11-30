//! Typed row identifiers.

/// Defines the identifier of a row of one table: a newtype over the SQLite
/// `rowid`, so that an id of one table cannot be passed where an id of
/// another table is expected.
macro_rules! row_id {
	($(#[$attribute:meta])* $name:ident) => {
		$(#[$attribute])*
		#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
		pub struct $name(i64);

		impl $name
		{
			/// Wraps a raw row id, for example one typed on the command line.
			#[must_use]
			pub const fn new(value: i64) -> Self
			{
				Self(value)
			}

			/// The raw row id.
			#[must_use]
			pub const fn get(self) -> i64
			{
				self.0
			}
		}

		impl ::std::fmt::Display for $name
		{
			fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result
			{
				::std::fmt::Display::fmt(&self.0, formatter)
			}
		}

		impl ::rusqlite::types::ToSql for $name
		{
			fn to_sql(&self) -> ::rusqlite::Result<::rusqlite::types::ToSqlOutput<'_>>
			{
				Ok(::rusqlite::types::ToSqlOutput::from(self.0))
			}
		}

		impl ::rusqlite::types::FromSql for $name
		{
			fn column_result(
				value: ::rusqlite::types::ValueRef<'_>,
			) -> ::rusqlite::types::FromSqlResult<Self>
			{
				<i64 as ::rusqlite::types::FromSql>::column_result(value).map(Self)
			}
		}
	};
}

pub(crate) use row_id;
