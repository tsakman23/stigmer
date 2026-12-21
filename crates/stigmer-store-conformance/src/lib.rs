//! stigmer-store-conformance: the behaviour every `Store` backend must show.
//!
//! A backend's test calls [`run_all`] with a [`Fixture`] that makes fresh, empty stores and
//! second handles on a store's database. Each scenario panics with its name when the backend
//! gets something wrong. Run it on a multi-thread tokio runtime: the concurrency scenarios spawn
//! tasks.
//!
//! This is test-support code: panics are its assertion mechanism, so it uses `panic!` and the
//! `assert!` family where library code would return errors.

mod archive;
mod boards;
mod chain_batches;
mod channels;
mod cross_instance;
mod cross_instance_identity;
mod events;
mod fixture;
mod idempotency;
mod identity;
mod identity_adoption;
mod identity_archive;
mod identity_audit;
mod identity_audit_failures;
mod identity_credentials;
mod identity_enable;
mod identity_invites;
mod identity_join;
mod identity_log;
mod identity_members;
mod identity_sessions;
mod message_author_kind;
mod message_seq;
mod posts;
mod reads;
mod reads_thread_page_edges;
mod reads_thread_pages;
mod reads_threads;
mod support;
mod tasks_actions;
mod tasks_board;
mod tasks_claim_key;
mod tasks_claim_wait;
mod tasks_claims;
mod tasks_create;
mod tasks_cross;
mod tasks_edges;
mod tasks_flow;
mod tasks_late;
mod tasks_list;
mod tasks_support;
mod wait;

use std::future::Future;

use stigmer_store::{IdentityStore, Store, TaskStore};

pub use fixture::Fixture;

/// Runs the store, identity and cross-instance suites, each scenario against fresh stores from
/// `fixture`, then prints one summary line naming [`Fixture::CROSS_PROCESS_WAKE`].
pub async fn run_all<X>(fixture: &X)
where
    X: Fixture,
    X::Store: IdentityStore,
{
    let factory = || fixture.fresh();
    run_store_suite(factory).await;
    chain_batches::a_long_chain_verifies_in_batches(fixture).await;
    chain_batches::chain_edges_verify_at_tiny_batch_sizes(fixture).await;
    identity::run_identity_suite(factory).await;
    cross_instance::run_cross_instance_suite(fixture).await;
    cross_instance::run_cross_instance_identity_suite(fixture).await;
    support::ok(
        fixture::write_summary(&mut std::io::stderr().lock(), X::CROSS_PROCESS_WAKE),
        "conformance: summary line",
    );
}

/// Runs every task scenario (ADR 0023), claim races first, each against fresh stores from
/// `fixture`. Kept apart from [`run_all`] so a backend can wire it when it implements
/// `TaskStore`.
pub async fn run_task_suite<X>(fixture: &X)
where
    X: Fixture,
    X::Store: TaskStore + IdentityStore,
{
    let fresh = || fixture.fresh();
    tasks_claims::many_claimers_one_winner(fixture).await;
    tasks_claims::an_expired_worker_never_beats_the_takeover(fixture).await;
    tasks_edges::concurrent_creates_never_pass_the_open_limit(fixture).await;
    tasks_cross::a_wait_wakes_for_a_claim_on_the_other_handle(fixture).await;
    tasks_cross::an_expired_lease_from_the_other_handle_is_claimable(fixture).await;
    tasks_edges::create_checks_the_board_before_the_batch(fresh().await).await;
    tasks_edges::a_bridge_is_refused_before_the_queue_is_read(fresh().await).await;
    tasks_edges::a_failed_dependency_does_not_cascade(fresh().await).await;
    tasks_edges::expiry_notes_and_dependents_keep_the_chain(fresh().await).await;
    tasks_claims::claim_next_expires_overdue_claims_first(fresh().await).await;
    tasks_claims::expire_overdue_sweeps_live_boards(fresh().await).await;
    tasks_claims::bridges_and_other_principals_cannot_claim(fresh().await).await;
    tasks_claims::assignees_must_be_members_and_removed_members_claims_expire(fresh().await).await;
    tasks_create::create_posts_the_brief_and_reads_back(fresh().await).await;
    tasks_create::unknown_task_or_another_boards_task_is_not_found(fresh().await).await;
    tasks_create::a_batch_wires_keys_and_waits_on_its_dependencies(fresh().await).await;
    tasks_create::a_refused_batch_writes_nothing(fresh().await).await;
    tasks_create::create_with_a_key_replays_and_refuses_a_changed_request(fresh().await).await;
    tasks_list::the_open_task_limit_is_checked_at_creation(fresh().await).await;
    tasks_list::list_tasks_filters_and_pages_in_creation_order(fresh().await).await;
    tasks_flow::finishing_a_dependency_moves_its_dependents(fresh().await).await;
    tasks_flow::dependents_move_in_the_same_transaction(fixture).await;
    tasks_actions::only_a_person_clears_an_approval(fresh().await).await;
    tasks_actions::cancel_ends_a_lease(fresh().await).await;
    tasks_actions::a_note_is_a_reply_in_the_tasks_thread(fresh().await).await;
    tasks_actions::admin_actions_write_their_audit_row(fresh().await).await;
    tasks_board::an_archived_board_refuses_task_writes(fresh().await).await;
    tasks_board::each_action_records_its_event_and_the_chain_holds(fresh().await).await;
    tasks_board::waits_wake_on_task_events(fresh().await).await;
    tasks_claim_wait::a_waiting_claim_never_misses_a_task(fresh().await).await;
    tasks_claim_key::a_keyed_claim_replays_while_its_lease_lives(fresh().await).await;
    tasks_claim_key::a_claim_key_belongs_to_its_actor(fresh().await).await;
    tasks_claim_key::a_dead_lease_is_not_replayed(fresh().await).await;
    tasks_claim_key::an_ended_claim_is_not_replayed(fresh().await).await;
    tasks_claim_key::without_a_key_a_second_claim_takes_another_task(fresh().await).await;
    tasks_claim_key::a_new_claim_of_the_task_drops_its_key(fresh().await).await;
    tasks_claim_key::a_replay_wakes_no_waiter(fresh().await).await;
    tasks_claim_key::two_claims_with_one_key_claim_once(fixture).await;
    tasks_claim_wait::a_lease_is_dead_only_past_its_grace(fresh().await).await;
    tasks_late::a_refused_late_call_keeps_the_expiry(fresh().await).await;
    tasks_late::a_refused_late_call_writes_nothing_of_its_own(fresh().await).await;
    tasks_late::a_refused_late_call_wakes_waiters_only_with_an_expiry(fixture).await;
    tasks_late::a_late_call_and_a_takeover_record_one_expiry(fixture).await;
}

/// Runs every `Store` scenario, each against a fresh store from `factory`.
async fn run_store_suite<S, F, Fut>(factory: F)
where
    S: Store,
    F: Fn() -> Fut,
    Fut: Future<Output = S>,
{
    posts::first_post_creates_thread_with_event_seq_1(factory().await).await;
    posts::reply_appends_event_seq_2_and_keeps_thread_id(factory().await).await;
    posts::sequence_is_gapless_under_50_concurrent_posts(factory().await).await;
    posts::reply_to_unknown_thread_is_not_found(factory().await).await;
    posts::reply_to_a_reply_is_not_found(factory().await).await;
    posts::post_to_unknown_board_is_not_found(factory().await).await;
    posts::concurrent_posts_keep_summaries_equal_to_messages(factory().await).await;
    posts::post_with_nul_text_or_label_is_refused_and_stores_nothing(factory().await).await;
    idempotency::same_key_same_author_returns_original_and_replayed_true(factory().await).await;
    idempotency::same_key_writes_exactly_one_event(factory().await).await;
    idempotency::same_key_different_author_is_a_new_message(factory().await).await;
    idempotency::same_key_different_text_is_conflict(factory().await).await;
    message_seq::posted_message_carries_the_sequence_of_its_event(factory().await).await;
    message_seq::read_thread_messages_carry_the_sequence_of_their_events(factory().await).await;
    message_seq::every_event_names_a_message_carrying_its_sequence(factory().await).await;
    message_seq::idempotent_replay_returns_the_original_sequence(factory().await).await;
    reads::read_channel_lists_threads_newest_first_and_filters_by_prefix(factory().await).await;
    reads::read_channel_matches_whole_path_segments_only(factory().await).await;
    reads::read_channel_paginates_with_before_and_clamps_limit(factory().await).await;
    reads::read_channel_preview_is_200_chars_not_bytes(factory().await).await;
    reads::read_thread_returns_root_and_replies_in_order(factory().await).await;
    reads::read_thread_of_unknown_id_reply_or_other_board_is_not_found(factory().await).await;
    reads::ordering_never_depends_on_wall_clock_time_at_the_store_level(factory().await).await;
    reads_thread_pages::a_long_thread_pages_forward_backward_and_from_the_end(factory().await)
        .await;
    reads_thread_pages::a_thread_without_replies_reads_an_empty_page(factory().await).await;
    reads_thread_pages::replies_posted_between_pages_follow_the_cursor(factory().await).await;
    reads_thread_pages::a_paged_read_of_anything_but_a_thread_root_is_not_found(factory().await)
        .await;
    reads_thread_page_edges::a_thread_of_exactly_the_limit_is_one_page_and_one_more_is_two(
        factory().await,
    )
    .await;
    reads_thread_page_edges::a_limit_of_one_walks_every_reply_once_both_ways(factory().await).await;
    reads_thread_page_edges::a_root_alone_reads_an_empty_page_at_limit_one(factory().await).await;
    reads_thread_page_edges::a_page_before_the_first_reply_is_empty_with_the_thread_after(
        factory().await,
    )
    .await;
    reads_thread_page_edges::a_position_past_what_sql_stores_neither_panics_nor_wraps(
        factory().await,
    )
    .await;
    reads_thread_page_edges::threads_of_other_and_archived_boards_read_as_read_thread_does(
        factory().await,
    )
    .await;
    reads_threads::read_channel_orders_by_last_event_sequence_not_wall_clock(factory().await).await;
    reads_threads::reply_moves_its_thread_to_the_top_and_updates_count_and_preview_stays_the_root(
        factory().await,
    )
    .await;
    reads_threads::pagination_returns_every_thread_exactly_once_across_pages_with_tied_times(
        factory().await,
    )
    .await;
    reads_threads::summaries_are_consistent_after_random_operations(factory().await).await;
    channels::list_channels_of_an_empty_board_is_empty(factory().await).await;
    channels::list_channels_orders_by_latest_activity_and_counts_thread_roots(factory().await)
        .await;
    channels::list_channels_matches_whole_path_segments_only(factory().await).await;
    channels::list_channels_clamps_the_limit_to_1_and_the_maximum(factory().await).await;
    channels::list_channels_works_on_archived_boards_and_keeps_boards_apart(factory().await).await;
    channels::list_channels_of_an_unknown_board_is_not_found(factory().await).await;
    channels::list_channels_round_trips_the_longest_paths(factory().await).await;
    events::head_is_none_on_an_empty_board_then_the_latest_cursor(factory().await).await;
    events::events_after_none_returns_from_start(factory().await).await;
    events::events_after_resumes_after_a_cursor_and_clamps_limit(factory().await).await;
    events::events_after_filters_by_channel_thread_and_label(factory().await).await;
    events::events_after_future_cursor_is_invalid_cursor(factory().await).await;
    events::events_after_malformed_cursor_is_invalid_cursor(factory().await).await;
    events::events_after_unknown_board_is_not_found(factory().await).await;
    wait::wait_past_returns_true_when_a_post_lands_during_the_wait(factory().await).await;
    wait::wait_past_returns_false_on_timeout(factory().await).await;
    wait::wait_past_does_not_wake_for_events_before_the_cursor(factory().await).await;
    wait::wait_past_returns_true_at_once_when_head_is_already_past(factory().await).await;
    wait::wait_past_future_cursor_is_invalid_cursor_without_waiting(factory().await).await;
    wait::wait_past_is_not_woken_by_an_idempotent_replay(factory().await).await;
    boards::create_board_then_get_and_list(factory().await).await;
    boards::create_duplicate_board_is_board_exists(factory().await).await;
    boards::concurrent_create_board_has_one_winner(factory().await).await;
    boards::main_exists_on_a_fresh_store(factory().await).await;
    boards::boards_are_isolated_sequences_start_at_1_per_board(factory().await).await;
    boards::unknown_board_is_not_found_from_every_method(factory().await).await;
    archive::post_to_archived_board_is_board_archived_and_uses_no_sequence_number(factory().await)
        .await;
    archive::archived_board_is_still_readable(factory().await).await;
    archive::archive_is_idempotent_and_keeps_first_timestamp(factory().await).await;
    archive::archive_main_is_refused_and_main_stays_writable(factory().await).await;
}
