//! Ordered table migrations. Append only: a released step never changes.
use crate::Result;
use sqlx::SqliteConnection;

pub(super) struct Step {
    pub version: i64,
    /// Rebuilds a table: back up the file first and disable foreign keys.
    pub rebuild: bool,
    /// Executed inside the step's transaction. Version 1 runs Rust instead.
    sql: &'static str,
}

const STEPS: &[Step] = &[
    Step {
        version: 1,
        rebuild: false,
        sql: "",
    },
    Step {
        version: 2,
        rebuild: true,
        sql: include_str!("v2_attachments.sql"),
    },
    Step {
        version: 3,
        rebuild: false,
        sql: include_str!("v3_receipts.sql"),
    },
    Step {
        version: 4,
        rebuild: false,
        sql: include_str!("v4_peers.sql"),
    },
    Step {
        version: 5,
        rebuild: true,
        sql: include_str!("v5_milliseconds.sql"),
    },
    Step {
        version: 6,
        rebuild: true,
        sql: include_str!("v6_direction.sql"),
    },
    Step {
        version: 7,
        rebuild: true,
        sql: include_str!("v7_lifecycle.sql"),
    },
    Step {
        version: 8,
        rebuild: false,
        sql: include_str!("v8_native_image.sql"),
    },
    Step {
        version: 9,
        rebuild: false,
        sql: include_str!("v9_relocations.sql"),
    },
    Step {
        version: 10,
        rebuild: false,
        sql: include_str!("v10_shakes.sql"),
    },
    Step {
        version: 11,
        rebuild: false,
        sql: include_str!("v11_mcp_sends.sql"),
    },
    Step {
        version: 12,
        rebuild: false,
        sql: include_str!("v12_queued_time.sql"),
    },
];

pub(super) const LATEST: i64 = STEPS[STEPS.len() - 1].version;

pub(super) fn pending(version: i64) -> impl Iterator<Item = &'static Step> {
    STEPS.iter().filter(move |step| step.version > version)
}

pub(super) async fn run(db: &mut SqliteConnection, step: &Step, fts: bool) -> Result<()> {
    match step.version {
        1 => super::baseline(db, fts).await,
        _ => {
            sqlx::raw_sql(step.sql).execute(&mut *db).await?;
            Ok(())
        }
    }
}
