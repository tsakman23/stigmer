//! stigmer-core: domain types and validation rules. No async; the only I/O is the wall-clock
//! read in [`now_ms`].

mod clock;
mod credentials;
mod error;
mod event;
mod identity;
mod ids;
mod labels;
mod loopback;
mod message;
mod model;
mod wire;

pub mod task;

pub use clock::now_ms;
pub use credentials::{
    generate_secret, generate_session_secret, hash_secret, hashes_match, parse_secret,
    parse_session_secret, secrets_match, sha256_hex, NewSecret, NewSessionSecret, SecretKind,
    SessionId, TokenId, INVITE_PREFIX, SESSION_PREFIX, TOKEN_PREFIX,
};
pub use error::CoreError;
pub use event::{event_hash, Cursor, Event, EventKind, HashInput, GENESIS_HASH, HASH_VERSION};
pub use identity::{PrincipalKind, Role};
pub use ids::{
    BoardId, ChannelPath, MessageId, Principal, MAX_CHANNEL_SEGMENTS, MAX_PRINCIPAL_CHARS,
};
pub use labels::{parse_labels, Label, MAX_LABELS};
pub use loopback::is_loopback_host;
pub use message::{
    check_text_and_labels, IdempotencyKey, NewMessage, Target, MAX_IDEMPOTENCY_KEY_CHARS,
    MAX_MESSAGE_CHARS,
};
pub use model::{
    BoardInfo, ChannelSummary, EventFilter, Message, Page, Posted, Thread, ThreadPage,
    ThreadPageRequest, ThreadPosition, ThreadSummary, CHANNEL_LIST_DEFAULT_LIMIT,
    CHANNEL_LIST_MAX_LIMIT, THREAD_PAGE_DEFAULT_LIMIT, THREAD_PAGE_MAX_LIMIT,
};
pub use wire::{
    BoardSummary, BoardsResponse, ChannelListResponse, ChannelsResponse, CreateBoardRequest,
    ErrorBody, ErrorCode, ErrorDetail, EventsResponse, InviteRequest, InviteResponse, JoinRequest,
    JoinResponse, MemberInfo, MembersResponse, PostRequest, ServerMode, TokenInfo, TokensResponse,
    WhoAmI, MAX_WAIT_SECS,
};
