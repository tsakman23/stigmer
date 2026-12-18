//! The M3 exit test (design section 9): real stigmerd processes and the real stigmer CLI. A lead
//! creates a plan with dependencies and a pool of worker processes runs it in dependency order; a
//! worker SIGKILLed mid-task loses its task to the lease sweep and another worker finishes it; 16
//! simultaneous claimers of one task yield one winner, every time; an approval block is refused
//! to an agent and cleared by a person; a completion note is a framed reply in the task's thread.
//! Every scenario ends by verifying the board's hash chain on the database. Each runs on SQLite
//! (one server) and on Postgres (two servers on one schema, callers spread over both).
//!
//! The killed-worker scenarios wait out the shortest lease (30 s) plus the 5 s grace, about 40 s
//! each: one per backend, by design.

mod common;
mod e2e_m3_scenarios;

use common::fleet::Fleet;
use e2e_m3_scenarios::{approval_gate, killed_worker, lead_and_pool, many_claimers, note_trail};

#[test]
fn a_lead_and_a_pool_of_workers_run_a_plan_in_dependency_order() {
    lead_and_pool(Fleet::sqlite(false));
}

#[test]
fn a_killed_worker_loses_its_task_to_the_sweep_and_another_finishes_it() {
    killed_worker(Fleet::sqlite(false));
}

#[test]
fn sixteen_claimers_of_one_task_have_exactly_one_winner() {
    many_claimers(Fleet::sqlite(false));
}

#[test]
fn an_approval_block_is_cleared_by_a_person_and_never_by_an_agent() {
    approval_gate(Fleet::sqlite(true));
}

#[test]
fn a_completion_note_is_a_framed_reply_in_the_tasks_thread() {
    note_trail(Fleet::sqlite(false));
}

/// The same scenarios on two servers sharing one Postgres schema.
mod with_postgres {
    use super::common::fleet::Fleet;
    use super::e2e_m3_scenarios::{
        approval_gate, killed_worker, lead_and_pool, many_claimers, note_trail,
    };

    #[test]
    fn a_lead_and_a_pool_of_workers_run_a_plan_in_dependency_order() {
        if let Some(f) = Fleet::postgres("m3_lead_and_pool", false) {
            lead_and_pool(f);
        }
    }

    #[test]
    fn a_killed_worker_loses_its_task_to_the_sweep_and_another_finishes_it() {
        if let Some(f) = Fleet::postgres("m3_killed_worker", false) {
            killed_worker(f);
        }
    }

    #[test]
    fn sixteen_claimers_of_one_task_have_exactly_one_winner() {
        if let Some(f) = Fleet::postgres("m3_many_claimers", false) {
            many_claimers(f);
        }
    }

    #[test]
    fn an_approval_block_is_cleared_by_a_person_and_never_by_an_agent() {
        if let Some(f) = Fleet::postgres("m3_approval_gate", true) {
            approval_gate(f);
        }
    }

    #[test]
    fn a_completion_note_is_a_framed_reply_in_the_tasks_thread() {
        if let Some(f) = Fleet::postgres("m3_note_trail", false) {
            note_trail(f);
        }
    }
}
