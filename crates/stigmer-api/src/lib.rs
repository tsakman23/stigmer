//! stigmer-api: the HTTP surface of a board.

mod admin_routes;
mod audit;
mod auth;
mod authz;
mod body_deadline;
mod config;
mod error;
mod host_guard;
mod ipnet;
mod join_routes;
mod limits;
mod ratelimit;
mod read_routes;
mod routes;
mod session_auth;
mod session_routes;
mod task_routes;
mod viewer;
mod wait;

pub use auth::PeerAddr;
pub use authz::{Action, AllowAll, Authenticated, Authorize, Denied, RoleAuthorize, Scope};
pub use config::{ApiConfig, Clock, Warn, DEFAULT_SESSION_IDLE, DEFAULT_SESSION_MAX};
pub use ipnet::{IpNet, IpNetError};
pub use limits::Limits;
pub use routes::router;
