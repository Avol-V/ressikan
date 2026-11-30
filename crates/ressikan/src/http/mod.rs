//! The HTTP side of the server: the router and its handlers.
//!
//! The rules that every handler follows:
//!
//! - a success is answered only after the storage has committed what the
//!   request brought;
//! - a failure of the server itself is answered with a 5xx status, never
//!   with a 4xx one: clients drop a request that got a 400 and repeat one
//!   that got a 500;
//! - a token never gets into the log, so the log has paths without query
//!   strings and no header values except `User-Agent`.

mod body;
mod fallback;
mod health;
mod listenbrainz;
mod pages;
mod request_log;
mod state;
mod static_files;
#[cfg(test)]
mod testing;

use axum::Router;
use axum::middleware;
use axum::routing::get;
use axum::routing::post;

pub(crate) use self::state::AppState;

/// Builds the router with every route of the server.
pub(crate) fn router(state: AppState) -> Router
{
	Router::new()
		.route("/", get(pages::home::show))
		.route(static_files::ROUTE, get(static_files::serve))
		.route("/healthz", get(health::check))
		.route(
			listenbrainz::VALIDATE_TOKEN_PATH,
			get(listenbrainz::validate_token::handle),
		)
		.route(
			listenbrainz::SUBMIT_LISTENS_PATH,
			post(listenbrainz::submit_listens::handle),
		)
		.fallback(fallback::not_found)
		.method_not_allowed_fallback(fallback::method_not_allowed)
		.layer(middleware::from_fn(request_log::log_request))
		.with_state(state)
}
