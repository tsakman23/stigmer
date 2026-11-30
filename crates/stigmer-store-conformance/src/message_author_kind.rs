//! Every message carries the kind of its author's membership on the board when it was posted
//! (ADR 0017): `post` records it in its own transaction, so it stays after the member is
//! removed; a local author, or any author who is not a member of the board, has none. Every
//! path that returns a message (post, replay, thread read) reports the stored kind.

use stigmer_core::{BoardId, Message, MessageId, PrincipalKind, Role};
use stigmer_store::{Adoption, IdentityStore, Store};

use crate::identity::NOW;
use crate::support::{board, board_created, member_removed, ok, principal};
use crate::support::{keyed, new_thread_on, post_ok, reply_on};

/// Adds `name` to `on` as a member of `kind`.
async fn join<S: IdentityStore>(
    store: &S,
    on: &BoardId,
    name: &str,
    kind: PrincipalKind,
    scenario: &str,
) {
    let added = store
        .add_member(on, &principal(name), kind, Role::Member, NOW)
        .await;
    ok(added, format_args!("{scenario}: add {name} to {on}"));
}

/// The root and replies of `thread` on `on`, in order.
async fn thread_on<S: Store>(
    store: &S,
    on: &BoardId,
    thread: &MessageId,
    scenario: &str,
) -> Vec<Message> {
    let read = ok(
        store.read_thread(on, thread).await,
        format_args!("{scenario}: read_thread failed"),
    );
    let mut messages = vec![read.root];
    messages.extend(read.replies);
    messages
}

/// `(author, author_kind)` of each message.
fn kinds(messages: &[Message]) -> Vec<(String, Option<PrincipalKind>)> {
    messages
        .iter()
        .map(|m| (m.author.as_str().to_owned(), m.author_kind))
        .collect()
}

fn kinds_of(list: &[(&str, Option<PrincipalKind>)]) -> Vec<(String, Option<PrincipalKind>)> {
    list.iter()
        .map(|(name, kind)| ((*name).to_owned(), *kind))
        .collect()
}

pub(crate) async fn posts_carry_the_kind_of_the_authors_membership<S: Store + IdentityStore>(
    store: S,
) {
    const SCENARIO: &str = "posts_carry_the_kind_of_the_authors_membership";
    let (main, research) = (BoardId::main(), board("research"));
    ok(
        store
            .create_board(&research, None, board_created(&research, NOW))
            .await,
        SCENARIO,
    );
    join(&store, &main, "alice", PrincipalKind::Human, SCENARIO).await;
    join(&store, &main, "bot", PrincipalKind::Agent, SCENARIO).await;
    join(&store, &main, "intake", PrincipalKind::Bridge, SCENARIO).await;
    // A member of another board only, and of another kind there: neither leaks onto main.
    join(&store, &research, "rex", PrincipalKind::Agent, SCENARIO).await;
    join(&store, &research, "alice", PrincipalKind::Agent, SCENARIO).await;

    let root = post_ok(&store, new_thread_on(&main, "eng", "bot", "root"), SCENARIO).await;
    let thread = &root.message.id;
    let mut posted = vec![root.message.clone()];
    for author in ["alice", "intake", "zed", "rex"] {
        let answer = post_ok(&store, reply_on(&main, thread, author, "reply"), SCENARIO).await;
        posted.push(answer.message);
    }
    let want = kinds_of(&[
        ("bot", Some(PrincipalKind::Agent)),
        ("alice", Some(PrincipalKind::Human)),
        ("intake", Some(PrincipalKind::Bridge)),
        ("zed", None),
        ("rex", None),
    ]);
    assert_eq!(kinds(&posted), want, "{SCENARIO}: the post results");
    let read = thread_on(&store, &main, thread, SCENARIO).await;
    assert_eq!(kinds(&read), want, "{SCENARIO}: read_thread");
    assert_eq!(read, posted, "{SCENARIO}: read as posted");

    let elsewhere = post_ok(
        &store,
        new_thread_on(&research, "eng", "alice", "on research"),
        SCENARIO,
    )
    .await;
    assert_eq!(
        elsewhere.message.author_kind,
        Some(PrincipalKind::Agent),
        "{SCENARIO}: the kind of the membership on the board posted to"
    );
}

pub(crate) async fn a_removed_members_messages_keep_their_kind<S: Store + IdentityStore>(store: S) {
    const SCENARIO: &str = "a_removed_members_messages_keep_their_kind";
    let main = BoardId::main();
    join(&store, &main, "bot", PrincipalKind::Agent, SCENARIO).await;
    join(&store, &main, "alice", PrincipalKind::Human, SCENARIO).await;
    let keyed_root = keyed(new_thread_on(&main, "eng", "bot", "root"), "root-1");
    let root = post_ok(&store, keyed_root.clone(), SCENARIO).await;
    let thread = &root.message.id;
    post_ok(&store, reply_on(&main, thread, "alice", "reply"), SCENARIO).await;
    post_ok(&store, reply_on(&main, thread, "bot", "again"), SCENARIO).await;

    let removed = store
        .remove_member(&main, &principal("bot"), member_removed(&main, NOW + 1))
        .await;
    ok(removed, format_args!("{SCENARIO}: remove bot"));
    let after = post_ok(
        &store,
        reply_on(&main, thread, "bot", "as a stranger"),
        SCENARIO,
    )
    .await;
    assert_eq!(
        after.message.author_kind, None,
        "{SCENARIO}: a post after the removal is not a member's"
    );
    assert_eq!(
        kinds(&thread_on(&store, &main, thread, SCENARIO).await),
        kinds_of(&[
            ("bot", Some(PrincipalKind::Agent)),
            ("alice", Some(PrincipalKind::Human)),
            ("bot", Some(PrincipalKind::Agent)),
            ("bot", None),
        ]),
        "{SCENARIO}: the kind was stored when each message was posted"
    );
    let replayed = post_ok(&store, keyed_root, SCENARIO).await;
    assert!(replayed.replayed, "{SCENARIO}: the retry is a replay");
    assert_eq!(
        replayed.message, root.message,
        "{SCENARIO}: a replay after the removal returns the original kind"
    );
}

pub(crate) async fn idempotent_replay_returns_the_original_author_kind<S: Store + IdentityStore>(
    store: S,
) {
    const SCENARIO: &str = "idempotent_replay_returns_the_original_author_kind";
    let main = BoardId::main();
    join(&store, &main, "bot", PrincipalKind::Agent, SCENARIO).await;
    let as_member = keyed(new_thread_on(&main, "eng", "bot", "member"), "m-1");
    let first = post_ok(&store, as_member.clone(), SCENARIO).await;
    let again = post_ok(&store, as_member, SCENARIO).await;
    assert!(again.replayed, "{SCENARIO}: member retry replays");
    assert_eq!(
        again.message.author_kind,
        Some(PrincipalKind::Agent),
        "{SCENARIO}: member replay"
    );
    assert_eq!(again.message, first.message, "{SCENARIO}: member replay");

    // Posted as a local author, then made a member: the replay still says what was stored.
    let as_local = keyed(new_thread_on(&main, "eng", "zed", "local"), "l-1");
    let local = post_ok(&store, as_local.clone(), SCENARIO).await;
    assert_eq!(local.message.author_kind, None, "{SCENARIO}: local post");
    join(&store, &main, "zed", PrincipalKind::Human, SCENARIO).await;
    let again = post_ok(&store, as_local, SCENARIO).await;
    assert!(again.replayed, "{SCENARIO}: local retry replays");
    assert_eq!(
        again.message, local.message,
        "{SCENARIO}: a replay returns the kind stored with the original post"
    );
}

pub(crate) async fn adopting_local_authors_sets_the_kind_of_their_messages<
    S: Store + IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str = "adopting_local_authors_sets_the_kind_of_their_messages";
    let (main, research) = (BoardId::main(), board("research"));
    ok(
        store
            .create_board(&research, None, board_created(&research, NOW))
            .await,
        SCENARIO,
    );
    let root = post_ok(
        &store,
        new_thread_on(&main, "eng", "alice", "root"),
        SCENARIO,
    )
    .await;
    let thread = &root.message.id;
    for author in ["bob", "carol", "alice"] {
        post_ok(&store, reply_on(&main, thread, author, "reply"), SCENARIO).await;
    }
    let other = post_ok(
        &store,
        new_thread_on(&research, "eng", "alice", "elsewhere"),
        SCENARIO,
    )
    .await;
    assert!(
        kinds(&thread_on(&store, &main, thread, SCENARIO).await)
            .iter()
            .all(|(_, kind)| kind.is_none()),
        "{SCENARIO}: local authors have no kind"
    );

    let adoption = |name: &str, kind| Adoption {
        name: principal(name),
        kind,
        role: Role::Member,
    };
    let adopted = store
        .adopt_local_authors(
            &main,
            &[
                adoption("alice", PrincipalKind::Human),
                adoption("bob", PrincipalKind::Agent),
            ],
            NOW + 1,
        )
        .await;
    assert_eq!(
        adopted,
        Ok(3),
        "{SCENARIO}: alice's two messages and bob's one"
    );
    assert_eq!(
        kinds(&thread_on(&store, &main, thread, SCENARIO).await),
        kinds_of(&[
            ("alice", Some(PrincipalKind::Human)),
            ("bob", Some(PrincipalKind::Agent)),
            ("carol", None),
            ("alice", Some(PrincipalKind::Human)),
        ]),
        "{SCENARIO}: adopted history carries the new member's kind"
    );
    assert_eq!(
        thread_on(&store, &research, &other.message.id, SCENARIO).await[0].author_kind,
        None,
        "{SCENARIO}: other boards are untouched"
    );
}
