//! Ordered table migrations. Append only: a released step never changes.
use crate::Result;
use sqlx::SqliteConnection;

pub(super) struct Step {
    pub version: i64,
    /// Rebuilds a table: back up the file first and disable foreign keys.
    pub rebuild: bool,
}

const STEPS: &[Step] = &[Step {
    version: 1,
    rebuild: false,
}];

pub(super) const LATEST: i64 = STEPS[STEPS.len() - 1].version;

pub(super) fn pending(version: i64) -> impl Iterator<Item = &'static Step> {
    STEPS.iter().filter(move |step| step.version > version)
}

pub(super) async fn run(db: &mut SqliteConnection, version: i64, fts: bool) -> Result<()> {
    match version {
        1 => super::baseline(db, fts).await,
        _ => unreachable!("unknown schema version {version}"),
    }
}
