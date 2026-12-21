//! A store whose mutations or best-effort security log can be made to fail.
//!
//! An audited mutation writes its security log row inside the store's own transaction, so a
//! failing audit write cannot be injected from a wrapper: `fail_mutations` makes every audited
//! mutation fail as the store reports such a failure (a backend error, nothing changed). The
//! real rollback is proven against SQLite in `stigmer-store-sqlite/tests/audit_rollback.rs`.

#![allow(dead_code)]

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use stigmer_core::task::{Actor, NewTaskSpec, Task, TaskId};
use stigmer_core::{
    BoardId, BoardInfo, ChannelPath, ChannelSummary, Cursor, Event, EventFilter, IdempotencyKey,
    MessageId, NewMessage, Page, Posted, Principal, PrincipalKind, Role, SessionId, Thread,
    ThreadSummary, TokenId,
};
use stigmer_store::{
    Adoption, ChainReport, Consumed, Credential, EnableAudits, Entity, IdentityStore, Member, Mode,
    NewCredential, NewInvite, NewJoinCredential, SecurityEvent, Session, Store, StoreError,
    TaskChange, TaskFilter, TaskStore,
};
use stigmer_store_sqlite::SqliteStore;

pub struct LogFailingStore {
    pub inner: SqliteStore,
    /// While true, `log_security` (the best-effort log) fails with a backend error.
    pub fail_log: AtomicBool,
    /// While true, every audited mutation fails with a backend error and changes nothing.
    pub fail_mutations: AtomicBool,
    /// Runs once right after the next `archive_board_revoking`: a join that races in there.
    pub join_after_archive: Mutex<Option<JoinAttempt>>,
    /// What that join got.
    pub join_result: Mutex<Option<Result<Consumed, StoreError>>>,
    /// While true, `create_session` reports its credential gone (`NotFound`), as if it were
    /// deleted between sign-in's check and the insert.
    pub session_credential_gone: AtomicBool,
    /// How many times `touch_credential` was called.
    pub credential_touches: AtomicUsize,
    /// While true, `touch_credential` fails with a backend error and changes nothing.
    pub fail_touch: AtomicBool,
    /// While true, `touch_credential` reports its credential gone (`NotFound`), as if it were
    /// deleted between the request's checks and the stamp.
    pub touch_gone: AtomicBool,
    /// While true, `find_credential` fails with a backend error.
    pub fail_find_credential: AtomicBool,
}

/// A `consume_invite` call to make at a chosen moment.
pub struct JoinAttempt {
    pub id: TokenId,
    pub secret_hash: [u8; 32],
    pub name: Principal,
    pub credential: NewJoinCredential,
}

impl LogFailingStore {
    pub fn new(inner: SqliteStore) -> Self {
        Self {
            inner,
            fail_log: AtomicBool::new(false),
            fail_mutations: AtomicBool::new(false),
            join_after_archive: Mutex::new(None),
            join_result: Mutex::new(None),
            session_credential_gone: AtomicBool::new(false),
            credential_touches: AtomicUsize::new(0),
            fail_touch: AtomicBool::new(false),
            touch_gone: AtomicBool::new(false),
            fail_find_credential: AtomicBool::new(false),
        }
    }

    /// `mutation`, or the failure `fail_mutations` asks for without running it.
    async fn mutate<T>(
        &self,
        mutation: impl Future<Output = Result<T, StoreError>>,
    ) -> Result<T, StoreError> {
        if self.fail_mutations.load(Ordering::SeqCst) {
            return Err(StoreError::Backend("audit write failed".into()));
        }
        mutation.await
    }
}

impl Store for LogFailingStore {
    async fn create_board(
        &self,
        id: &BoardId,
        created_by: Option<&Principal>,
        audit: SecurityEvent,
    ) -> Result<BoardInfo, StoreError> {
        self.mutate(self.inner.create_board(id, created_by, audit))
            .await
    }

    fn get_board(
        &self,
        id: &BoardId,
    ) -> impl Future<Output = Result<BoardInfo, StoreError>> + Send {
        self.inner.get_board(id)
    }

    fn list_boards(&self) -> impl Future<Output = Result<Vec<BoardInfo>, StoreError>> + Send {
        self.inner.list_boards()
    }

    async fn archive_board(
        &self,
        id: &BoardId,
        audit: SecurityEvent,
    ) -> Result<BoardInfo, StoreError> {
        self.mutate(self.inner.archive_board(id, audit)).await
    }

    fn post(&self, msg: NewMessage) -> impl Future<Output = Result<Posted, StoreError>> + Send {
        self.inner.post(msg)
    }

    fn verify_chain(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<ChainReport, StoreError>> + Send {
        self.inner.verify_chain(board)
    }

    fn read_channel(
        &self,
        board: &BoardId,
        prefix: &ChannelPath,
        page: Page,
    ) -> impl Future<Output = Result<Vec<ThreadSummary>, StoreError>> + Send {
        self.inner.read_channel(board, prefix, page)
    }

    fn list_channels(
        &self,
        board: &BoardId,
        prefix: Option<&ChannelPath>,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<ChannelSummary>, StoreError>> + Send {
        self.inner.list_channels(board, prefix, limit)
    }

    fn read_thread(
        &self,
        board: &BoardId,
        thread: &MessageId,
    ) -> impl Future<Output = Result<Thread, StoreError>> + Send {
        self.inner.read_thread(board, thread)
    }

    fn events_after(
        &self,
        board: &BoardId,
        after: Option<&Cursor>,
        filter: &EventFilter,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<Event>, StoreError>> + Send {
        self.inner.events_after(board, after, filter, limit)
    }

    fn head(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Option<Cursor>, StoreError>> + Send {
        self.inner.head(board)
    }

    fn wait_past(
        &self,
        board: &BoardId,
        after: Option<&Cursor>,
        timeout: Duration,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        self.inner.wait_past(board, after, timeout)
    }
}

impl IdentityStore for LogFailingStore {
    fn mode(&self) -> impl Future<Output = Result<Mode, StoreError>> + Send {
        self.inner.mode()
    }

    async fn enable_network_mode(&self, audit: SecurityEvent) -> Result<(), StoreError> {
        self.mutate(self.inner.enable_network_mode(audit)).await
    }

    async fn enable_network(
        &self,
        credential: NewCredential,
        invite: Option<(NewInvite, SecurityEvent)>,
        audits: EnableAudits,
    ) -> Result<(), StoreError> {
        self.mutate(self.inner.enable_network(credential, invite, audits))
            .await
    }

    fn add_member(
        &self,
        board: &BoardId,
        name: &Principal,
        kind: PrincipalKind,
        role: Role,
        now_ms: i64,
    ) -> impl Future<Output = Result<Member, StoreError>> + Send {
        self.inner.add_member(board, name, kind, role, now_ms)
    }

    fn get_member(
        &self,
        board: &BoardId,
        name: &Principal,
    ) -> impl Future<Output = Result<Option<Member>, StoreError>> + Send {
        self.inner.get_member(board, name)
    }

    fn list_members(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Vec<Member>, StoreError>> + Send {
        self.inner.list_members(board)
    }

    async fn remove_member(
        &self,
        board: &BoardId,
        name: &Principal,
        audit: SecurityEvent,
    ) -> Result<(), StoreError> {
        self.mutate(self.inner.remove_member(board, name, audit))
            .await
    }

    fn list_local_authors(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Vec<Principal>, StoreError>> + Send {
        self.inner.list_local_authors(board)
    }

    fn adopt_local_authors(
        &self,
        board: &BoardId,
        adoptions: &[Adoption],
        now_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.adopt_local_authors(board, adoptions, now_ms)
    }

    async fn create_credential(
        &self,
        credential: NewCredential,
        audit: SecurityEvent,
    ) -> Result<(), StoreError> {
        self.mutate(self.inner.create_credential(credential, audit))
            .await
    }

    async fn issue_member_credential(
        &self,
        credential: NewCredential,
        max_live: u32,
        audit: SecurityEvent,
    ) -> Result<Member, StoreError> {
        self.mutate(
            self.inner
                .issue_member_credential(credential, max_live, audit),
        )
        .await
    }

    fn find_credential(
        &self,
        id: &TokenId,
    ) -> impl Future<Output = Result<Option<Credential>, StoreError>> + Send {
        let fail = self.fail_find_credential.load(Ordering::SeqCst);
        let find = self.inner.find_credential(id);
        async move {
            if fail {
                return Err(StoreError::Backend("credential read failed".into()));
            }
            find.await
        }
    }

    fn touch_credential(
        &self,
        id: &TokenId,
        now_ms: i64,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.credential_touches.fetch_add(1, Ordering::SeqCst);
        let fail = self.fail_touch.load(Ordering::SeqCst);
        let gone = self.touch_gone.load(Ordering::SeqCst);
        let missing = id.to_string();
        let touch = self.inner.touch_credential(id, now_ms);
        async move {
            if fail {
                return Err(StoreError::Backend("touch failed".into()));
            }
            if gone {
                return Err(StoreError::NotFound {
                    entity: Entity::Credential,
                    id: missing,
                });
            }
            touch.await
        }
    }

    fn list_credentials(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Vec<Credential>, StoreError>> + Send {
        self.inner.list_credentials(board)
    }

    async fn revoke_credential(
        &self,
        id: &TokenId,
        audit: SecurityEvent,
    ) -> Result<(), StoreError> {
        self.mutate(self.inner.revoke_credential(id, audit)).await
    }

    fn revoke_board_credentials(
        &self,
        board: &BoardId,
        keep_admins: bool,
        now_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner
            .revoke_board_credentials(board, keep_admins, now_ms)
    }

    async fn archive_board_revoking(
        &self,
        id: &BoardId,
        audit: SecurityEvent,
    ) -> Result<BoardInfo, StoreError> {
        let now_ms = audit.at_ms;
        let archived = self
            .mutate(self.inner.archive_board_revoking(id, audit))
            .await;
        let racer = self.join_after_archive.lock().unwrap().take();
        if let Some(j) = racer {
            let joined = self
                .inner
                .consume_invite(&j.id, &j.secret_hash, &j.name, now_ms, j.credential)
                .await;
            *self.join_result.lock().unwrap() = Some(joined);
        }
        archived
    }

    fn revoke_instance_credentials_except(
        &self,
        keep: &TokenId,
        now_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.revoke_instance_credentials_except(keep, now_ms)
    }

    async fn replace_instance_credential(
        &self,
        credential: NewCredential,
        audit: SecurityEvent,
    ) -> Result<u64, StoreError> {
        self.mutate(self.inner.replace_instance_credential(credential, audit))
            .await
    }

    async fn create_invite(
        &self,
        invite: NewInvite,
        audit: SecurityEvent,
    ) -> Result<(), StoreError> {
        self.mutate(self.inner.create_invite(invite, audit)).await
    }

    fn consume_invite(
        &self,
        id: &TokenId,
        secret_hash: &[u8; 32],
        name: &Principal,
        now_ms: i64,
        credential: NewJoinCredential,
    ) -> impl Future<Output = Result<Consumed, StoreError>> + Send {
        self.inner
            .consume_invite(id, secret_hash, name, now_ms, credential)
    }

    async fn create_session(
        &self,
        session: Session,
        audit: SecurityEvent,
    ) -> Result<(), StoreError> {
        if self.session_credential_gone.load(Ordering::SeqCst) {
            return Err(StoreError::NotFound {
                entity: Entity::Credential,
                id: session.credential_id.to_string(),
            });
        }
        self.mutate(self.inner.create_session(session, audit)).await
    }

    fn find_session(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Option<Session>, StoreError>> + Send {
        self.inner.find_session(id)
    }

    fn touch_session(
        &self,
        id: &SessionId,
        now_ms: i64,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.touch_session(id, now_ms)
    }

    async fn revoke_session(
        &self,
        id: &SessionId,
        audit: SecurityEvent,
    ) -> Result<bool, StoreError> {
        self.mutate(self.inner.revoke_session(id, audit)).await
    }

    fn delete_expired_sessions(
        &self,
        before_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.delete_expired_sessions(before_ms)
    }

    fn log_security(
        &self,
        event: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        let fail = self.fail_log.load(Ordering::SeqCst);
        let result = self.inner.log_security(event);
        async move {
            if fail {
                return Err(StoreError::Backend("log unavailable".into()));
            }
            result.await
        }
    }

    fn security_log(
        &self,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<SecurityEvent>, StoreError>> + Send {
        self.inner.security_log(limit)
    }
}

// Tasks pass straight through: the router serves the task routes too.
impl TaskStore for LogFailingStore {
    fn create_tasks(
        &self,
        board: &BoardId,
        actor: &Actor,
        specs: Vec<NewTaskSpec>,
        key: Option<IdempotencyKey>,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        self.inner.create_tasks(board, actor, specs, key, now_ms)
    }

    fn get_task(
        &self,
        board: &BoardId,
        id: &TaskId,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        self.inner.get_task(board, id)
    }

    fn list_tasks(
        &self,
        board: &BoardId,
        filter: &TaskFilter,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        self.inner.list_tasks(board, filter)
    }

    fn claim_next(
        &self,
        board: &BoardId,
        actor: &Actor,
        filter: &TaskFilter,
        lease_ms: i64,
        now_ms: i64,
        key: Option<&IdempotencyKey>,
    ) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send {
        self.inner
            .claim_next(board, actor, filter, lease_ms, now_ms, key)
    }

    fn act(
        &self,
        board: &BoardId,
        id: &TaskId,
        actor: &Actor,
        change: TaskChange,
        now_ms: i64,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        self.inner.act(board, id, actor, change, now_ms)
    }

    fn expire_overdue(
        &self,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<(BoardId, TaskId)>, StoreError>> + Send {
        self.inner.expire_overdue(now_ms)
    }
}
