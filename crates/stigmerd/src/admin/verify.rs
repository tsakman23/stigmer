//! `admin verify-chain`: recompute boards' hash chains and report each verdict. Prints board
//! names and counts only, never message text.

use stigmer_core::BoardId;
use stigmer_store::{ChainReport, Store, StoreError};

use super::output::print_stdout;
use super::store_failure;
use crate::Failure;

/// Checks `raw_boards` (every board when empty) and prints one verdict per board, as text or
/// JSON. Every check runs before anything is printed, so an unknown board prints nothing.
pub(super) async fn verify_chain<S: Store>(
    store: &S,
    raw_boards: &[String],
    json: bool,
) -> Result<(), Failure> {
    let boards = if raw_boards.is_empty() {
        store
            .list_boards()
            .await
            .map_err(|e| store_failure("cannot list the boards", &e))?
            .into_iter()
            .map(|b| b.id)
            .collect()
    } else {
        named_boards(raw_boards)?
    };
    let mut reports = Vec::with_capacity(boards.len());
    for board in boards {
        let report = match store.verify_chain(&board).await {
            Ok(report) => report,
            Err(StoreError::NotFound { .. }) => return Err(no_such_board(board.as_str())),
            Err(e) => return Err(store_failure("cannot check the chain", &e)),
        };
        reports.push((board, report));
    }
    print_stdout(&if json {
        format_json(&reports)
    } else {
        format_text(&reports)
    })?;
    let bad = reports.iter().filter(|(_, r)| !r.valid).count();
    if bad == 0 {
        Ok(())
    } else {
        Err(Failure::ChainInvalid(format!(
            "{bad} of {} boards failed the check",
            reports.len()
        )))
    }
}

/// The named boards in the order given, each once.
fn named_boards(raw_boards: &[String]) -> Result<Vec<BoardId>, Failure> {
    let mut boards: Vec<BoardId> = Vec::with_capacity(raw_boards.len());
    for raw in raw_boards {
        let board = BoardId::new(raw).map_err(|_| no_such_board(raw))?;
        if !boards.contains(&board) {
            boards.push(board);
        }
    }
    Ok(boards)
}

fn no_such_board(name: &str) -> Failure {
    Failure::Config(format!("no such board: {}", name.escape_debug()))
}

fn format_text(reports: &[(BoardId, ChainReport)]) -> String {
    let mut text = String::new();
    for (board, r) in reports {
        let line = match (r.valid, r.first_bad_seq) {
            (true, _) => format!("board {board}: valid, {} events\n", r.checked),
            (false, Some(seq)) => {
                format!(
                    "board {board}: INVALID at event {seq} after {} events\n",
                    r.checked
                )
            }
            (false, None) => format!(
                "board {board}: INVALID at the board head after {} events\n",
                r.checked
            ),
        };
        text.push_str(&line);
    }
    text
}

/// Written by hand: a board id is `[a-z0-9._-]`, so it needs no JSON escaping.
fn format_json(reports: &[(BoardId, ChainReport)]) -> String {
    let items: Vec<String> = reports
        .iter()
        .map(|(board, r)| {
            let bad = r.first_bad_seq.map_or("null".to_owned(), |s| s.to_string());
            format!(
                r#"{{"board":"{board}","valid":{},"checked":{},"first_bad_seq":{bad}}}"#,
                r.valid, r.checked
            )
        })
        .collect();
    format!("{{\"boards\":[{}]}}\n", items.join(","))
}
