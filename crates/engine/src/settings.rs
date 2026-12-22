//! Typed access to single rows of the `settings` table.

use bindiggity_contracts::ContractError;
use rusqlite::{Connection, OptionalExtension, params};
use serde::de::DeserializeOwned;

fn persistence(err: impl std::fmt::Display) -> ContractError {
    ContractError::Persistence(err.to_string())
}

/// `None` when the setting was never saved or no longer parses.
pub(crate) fn read<T: DeserializeOwned>(
    db: &Connection,
    key: &str,
) -> Result<Option<T>, ContractError> {
    let saved: Option<String> = db
        .query_row(
            "SELECT effective_value_json FROM settings WHERE key=?",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(persistence)?;
    Ok(saved.and_then(|json| serde_json::from_str(&json).ok()))
}

pub(crate) fn write(db: &Connection, key: &str, json: &str) -> Result<(), ContractError> {
    db.execute(
        "INSERT INTO settings(key,user_value_json,effective_value_json,updated_at_utc)
         VALUES(?1,?2,?2,unixepoch()) ON CONFLICT(key) DO UPDATE SET
            user_value_json=excluded.user_value_json,
            effective_value_json=excluded.effective_value_json,updated_at_utc=excluded.updated_at_utc",
        params![key, json],
    )
    .map(drop)
    .map_err(persistence)
}
