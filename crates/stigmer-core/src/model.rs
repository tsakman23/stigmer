//! Stored boards and messages, and the result of posting one.

use serde::{Deserialize, Serialize};

use crate::{BoardId, ChannelPath, Cursor, Event, Label, MessageId, Principal, PrincipalKind};

/// A message as stored on a board. A thread root has `thread_id == id`. `seq` is the sequence
/// number of the event that recorded the message: a thread root's `thread.created` event, a
/// reply's `message.replied` event. It is not part of the event hash; the store reads it from
/// the event log.
///
/// `author_kind` is the kind of the author's membership on the board when the message was
/// posted (ADR 0017), kept after the member is removed. It is `None` for a local (M0) author,
/// for any author who was not a member of the board, and for messages older than the stored
/// kind whose author was no longer a member. It is omitted from JSON when `None`, and JSON
/// without it parses as `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub board: BoardId,
    pub channel: ChannelPath,
    pub thread_id: MessageId,
    pub author: Principal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_kind: Option<PrincipalKind>,
    pub text: String,
    pub labels: Vec<Label>,
    pub at_ms: i64,
    pub seq: u64,
}

/// A board as the store keeps it. `created_by` is `None` for boards nobody created through the
/// store (`main`, made when the store opens). `archived_at_ms` is set once, when the board is
/// archived; an archived board refuses posts and stays readable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardInfo {
    pub id: BoardId,
    pub created_at_ms: i64,
    pub created_by: Option<Principal>,
    pub archived_at_ms: Option<i64>,
}

/// The outcome of a post: the stored message and the event that recorded it.
/// `replayed` is true when an earlier post with the same idempotency key was returned instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Posted {
    pub message: Message,
    pub event: Event,
    pub replayed: bool,
}

/// One page request for a channel read. `before` is the thread id of the last item of the
/// previous page; `limit` is clamped by the store to 1..=200.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub limit: u32,
    pub before: Option<MessageId>,
}

/// A thread as listed in a channel read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSummary {
    pub thread_id: MessageId,
    pub channel: ChannelPath,
    /// The first 200 characters of the root message text.
    pub root_text_preview: String,
    /// Number of replies, not counting the root.
    pub reply_count: u32,
    /// Time of the latest message in the thread, root included.
    pub last_at_ms: i64,
}

/// How many channels a channel list returns when the request names no limit.
pub const CHANNEL_LIST_DEFAULT_LIMIT: u32 = 200;
/// The most channels one channel list returns; a larger limit is clamped to this.
pub const CHANNEL_LIST_MAX_LIMIT: u32 = 500;

/// A channel as listed by a channel listing: a channel that holds at least one thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSummary {
    pub path: ChannelPath,
    /// Number of threads started in exactly this channel; replies are not counted.
    pub thread_count: u32,
    /// Sequence number of the latest event in any thread of exactly this channel.
    pub last_seq: u64,
}

/// A thread root and its replies, replies in event order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub root: Message,
    pub replies: Vec<Message>,
}

/// How many replies a thread page holds when the request names no limit.
pub const THREAD_PAGE_DEFAULT_LIMIT: u32 = 1000;
/// The most replies one thread page holds; a larger limit is clamped to this.
pub const THREAD_PAGE_MAX_LIMIT: u32 = 1000;

/// Where a thread page starts (ADR 0025). A cursor is a position in the board's log: it need not
/// be one of the thread's replies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ThreadPosition {
    /// The oldest replies.
    #[default]
    First,
    /// The oldest replies whose sequence is greater than the cursor's.
    After(Cursor),
    /// The newest replies whose sequence is less than the cursor's.
    Before(Cursor),
    /// The newest replies.
    Latest,
}

/// One page request for a thread read. `limit` is clamped by the store to
/// 1..=[`THREAD_PAGE_MAX_LIMIT`] and counts replies only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadPageRequest {
    pub limit: u32,
    pub position: ThreadPosition,
}

impl Default for ThreadPageRequest {
    fn default() -> Self {
        Self {
            limit: THREAD_PAGE_DEFAULT_LIMIT,
            position: ThreadPosition::First,
        }
    }
}

/// One page of a thread: the root (always) and up to a limit of replies, oldest first, with
/// where the page sits in the thread. `next_after` is the cursor of the last reply returned and
/// `prev_before` that of the first; both are absent when the page holds no reply. The fields add
/// to `Thread`'s in JSON, so a reader of `Thread` reads a page unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadPage {
    #[serde(flatten)]
    pub thread: Thread,
    /// Replies exist after the last reply returned.
    pub has_more_after: bool,
    /// Replies exist before the first reply returned.
    pub has_more_before: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_after: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_before: Option<Cursor>,
}

/// Narrows an event feed. Unset fields match everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFilter {
    /// Matches whole path segments: `research` matches `research/tls` but not `research2`.
    pub channel_prefix: Option<ChannelPath>,
    pub thread: Option<MessageId>,
    /// Matches events whose message carries exactly this label.
    pub label: Option<Label>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        event_hash, BoardId, ChannelPath, Cursor, Event, EventKind, HashInput, Label, MessageId,
        Principal, PrincipalKind, GENESIS_HASH,
    };

    fn sample() -> Posted {
        let id = MessageId::new("msg_0123456789abcdef01234567").unwrap();
        let channel = ChannelPath::new("eng/ops").unwrap();
        let author = Principal::new("alice").unwrap();
        let at_ms = 1_700_000_000_000;
        let message = Message {
            id: id.clone(),
            board: BoardId::main(),
            channel: channel.clone(),
            thread_id: id.clone(),
            author: author.clone(),
            author_kind: Some(PrincipalKind::Agent),
            text: "hello".to_owned(),
            labels: vec![Label::new("kind", "bug").unwrap()],
            at_ms,
            seq: 1,
        };
        let hash = event_hash(&HashInput {
            prev: GENESIS_HASH,
            seq: 1,
            kind: EventKind::ThreadCreated,
            actor: &author,
            message_id: &id,
            thread_id: &id,
            channel: &channel,
            at_ms,
        });
        let event = Event {
            seq: 1,
            cursor: Cursor::from_seq(1),
            kind: EventKind::ThreadCreated,
            actor: author,
            message_id: id.clone(),
            thread_id: id,
            channel,
            at_ms,
            hash,
        };
        Posted {
            message,
            event,
            replayed: false,
        }
    }

    #[test]
    fn read_types_roundtrip_through_json() {
        let posted = sample();
        let thread = Thread {
            root: posted.message.clone(),
            replies: vec![],
        };
        let json = serde_json::to_string(&thread).unwrap();
        assert_eq!(serde_json::from_str::<Thread>(&json).unwrap(), thread);

        let summary = ThreadSummary {
            thread_id: posted.message.id.clone(),
            channel: posted.message.channel.clone(),
            root_text_preview: "hello".to_owned(),
            reply_count: 0,
            last_at_ms: posted.message.at_ms,
        };
        let json = serde_json::to_string(&summary).unwrap();
        assert_eq!(
            serde_json::from_str::<ThreadSummary>(&json).unwrap(),
            summary
        );

        let channel = ChannelSummary {
            path: posted.message.channel.clone(),
            thread_count: 3,
            last_seq: 7,
        };
        let json = serde_json::to_string(&channel).unwrap();
        assert_eq!(
            json, r#"{"path":"eng/ops","thread_count":3,"last_seq":7}"#,
            "the wire shape"
        );
        assert_eq!(
            serde_json::from_str::<ChannelSummary>(&json).unwrap(),
            channel
        );
        let bad = r#"{"path":"Eng//Ops","thread_count":1,"last_seq":1}"#;
        assert!(serde_json::from_str::<ChannelSummary>(bad).is_err());

        let page = Page {
            limit: 10,
            before: Some(posted.message.id),
        };
        let json = serde_json::to_string(&page).unwrap();
        assert_eq!(serde_json::from_str::<Page>(&json).unwrap(), page);

        let filter = EventFilter::default();
        assert_eq!(filter.channel_prefix, None);
        assert_eq!(filter.thread, None);
        assert_eq!(filter.label, None);
        let json = serde_json::to_string(&filter).unwrap();
        assert_eq!(serde_json::from_str::<EventFilter>(&json).unwrap(), filter);
    }

    #[test]
    fn posted_roundtrips_through_json() {
        let posted = sample();
        let json = serde_json::to_string(&posted).unwrap();
        let back: Posted = serde_json::from_str(&json).unwrap();
        assert_eq!(back, posted);
    }

    #[test]
    fn board_info_roundtrips_through_json() {
        let info = BoardInfo {
            id: BoardId::new("research").unwrap(),
            created_at_ms: 1_700_000_000_000,
            created_by: Some(Principal::new("alice").unwrap()),
            archived_at_ms: Some(1_700_000_000_500),
        };
        let json = serde_json::to_string(&info).unwrap();
        assert_eq!(serde_json::from_str::<BoardInfo>(&json).unwrap(), info);

        let main = BoardInfo {
            id: BoardId::main(),
            created_at_ms: 0,
            created_by: None,
            archived_at_ms: None,
        };
        let json = serde_json::to_string(&main).unwrap();
        assert_eq!(serde_json::from_str::<BoardInfo>(&json).unwrap(), main);
    }

    #[test]
    fn board_info_deserialize_validates_fields() {
        let mut value = serde_json::to_value(BoardInfo {
            id: BoardId::main(),
            created_at_ms: 1,
            created_by: None,
            archived_at_ms: None,
        })
        .unwrap();
        value["created_by"] = serde_json::json!("Not A Principal");
        assert!(serde_json::from_value::<BoardInfo>(value).is_err());
    }

    #[test]
    fn message_serialises_the_sequence_of_its_event_as_seq() {
        let message = sample().message;
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(
            value["seq"],
            serde_json::json!(1),
            "the wire name and value"
        );
        assert_eq!(serde_json::from_value::<Message>(value).unwrap(), message);
    }

    #[test]
    fn message_serialises_the_author_kind_and_omits_it_when_unknown() {
        let mut message = sample().message;
        for (kind, wire) in [
            (PrincipalKind::Human, "human"),
            (PrincipalKind::Agent, "agent"),
            (PrincipalKind::Bridge, "bridge"),
        ] {
            message.author_kind = Some(kind);
            let value = serde_json::to_value(&message).unwrap();
            assert_eq!(
                value["author_kind"],
                serde_json::json!(wire),
                "the wire name"
            );
            assert_eq!(serde_json::from_value::<Message>(value).unwrap(), message);
        }

        message.author_kind = None;
        let value = serde_json::to_value(&message).unwrap();
        assert!(
            value.get("author_kind").is_none(),
            "no kind, no field: {value}"
        );
        assert_eq!(serde_json::from_value::<Message>(value).unwrap(), message);
    }

    #[test]
    fn message_json_without_author_kind_parses_as_none() {
        let mut value = serde_json::to_value(sample().message).unwrap();
        value.as_object_mut().unwrap().remove("author_kind");
        let parsed = serde_json::from_value::<Message>(value).unwrap();
        assert_eq!(parsed.author_kind, None, "JSON from an older server");

        let mut value = serde_json::to_value(sample().message).unwrap();
        value["author_kind"] = serde_json::json!("robot");
        assert!(
            serde_json::from_value::<Message>(value).is_err(),
            "an unknown kind is refused"
        );
    }

    #[test]
    fn message_deserialize_validates_fields() {
        let mut value = serde_json::to_value(sample().message).unwrap();
        value["channel"] = serde_json::json!("Eng//Ops");
        assert!(serde_json::from_value::<Message>(value).is_err());
    }
}
