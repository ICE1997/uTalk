//! The file container lives in the desktop crate. Only this module knows
//! which tables are archived. Values never supply table names or SQL.
use super::{Error, History, Result, TABLES, Table, tables_in};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

pub const MAX_BLOCK: usize = 8 * 1024 * 1024;
const TARGET_BYTES: usize = 1024 * 1024;
const TARGET_ROWS: usize = 1024;
pub(super) const STREAM_VERSION: u32 = 5;

#[derive(Serialize, Deserialize, Clone)]
pub struct ArchiveManifest {
    pub(super) version: u32,
    pub(super) device: String,
    pub(super) sequence: i64,
    /// Batches per archived table, a prefix of TABLES fixed by the version.
    pub(super) blocks: Vec<u64>,
    pub(super) bytes: u64,
}

impl ArchiveManifest {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn block_count(&self) -> u64 {
        self.blocks.iter().copied().fold(0, u64::saturating_add)
    }

    pub fn validate(&self) -> Result<()> {
        if tables_in(self.version, true) != Some(self.blocks.len())
            || self.block_count() > self.bytes / 5 // shortest nonempty table batch is [[0]]
            || self.bytes > self.block_count().saturating_mul(MAX_BLOCK as u64)
        {
            return Err(Error::Archive);
        }
        Ok(())
    }
}

/// Planning reads only integer lengths. The sink can preflight free space
/// before any rows are emitted, while still sharing the same SQLite snapshot.
pub enum ArchiveBlock<'a> {
    Manifest(&'a ArchiveManifest),
    Rows { table: usize, json: &'a str },
}

struct Range {
    table: usize,
    start: i64,
    end: i64,
    bytes: usize,
}

async fn plan_table(
    db: &mut SqliteConnection,
    table: usize,
    ranges: &mut Vec<Range>,
) -> Result<()> {
    let Table {
        view, columns, key, ..
    } = TABLES[table];
    // Read lengths in key order, including non-contiguous and negative IDs.
    // Keeping at most one descriptor per block avoids retaining message text.
    let sql = format!(
        "SELECT {key}, length(CAST(json_array({columns}) AS BLOB)) FROM {view}
         WHERE {key} >= ? ORDER BY {key} LIMIT 4096"
    );
    let mut cursor = i64::MIN;
    let mut count = 0;
    loop {
        let sizes: Vec<(i64, i64)> = sqlx::query_as(&sql)
            .bind(cursor)
            .fetch_all(&mut *db)
            .await?;
        let Some(&(last, _)) = sizes.last() else {
            break;
        };
        for &(id, length) in &sizes {
            let bytes = usize::try_from(length).map_err(|_| Error::ArchiveRow)?;
            if bytes + 2 > MAX_BLOCK {
                return Err(Error::ArchiveRow);
            }
            if count > 0
                && count < TARGET_ROWS
                && let Some(block) = ranges.last_mut()
                && block.bytes + 1 + bytes <= TARGET_BYTES
            {
                block.bytes += bytes + 1; // comma between rows
                block.end = id;
                count += 1;
            } else {
                ranges.push(Range {
                    table,
                    start: id,
                    end: id,
                    bytes: bytes + 2,
                });
                count = 1;
            }
        }
        if sizes.len() < 4096 || last == i64::MAX {
            break;
        }
        cursor = last + 1;
    }
    Ok(())
}

impl History {
    pub async fn backup_blocks(
        &self,
        mut emit: impl FnMut(ArchiveBlock<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let (device, sequence) =
            sqlx::query_as("SELECT device,value FROM installation CROSS JOIN message_sequence")
                .fetch_one(&mut *tx)
                .await?;
        let mut manifest = ArchiveManifest {
            version: STREAM_VERSION,
            device,
            sequence,
            blocks: vec![0; TABLES.len()],
            bytes: 0,
        };
        let mut ranges = Vec::new();
        for (table, count) in manifest.blocks.iter_mut().enumerate() {
            let previous = ranges.len();
            plan_table(&mut tx, table, &mut ranges).await?;
            *count = (ranges.len() - previous) as u64;
        }
        manifest.bytes = ranges.iter().map(|range| range.bytes as u64).sum();
        emit(ArchiveBlock::Manifest(&manifest))?;
        for range in ranges {
            let table = range.table;
            let Table {
                view, columns, key, ..
            } = TABLES[table];
            let sql = format!(
                "SELECT json_group_array(json_array({columns})) FROM {view} WHERE {key} BETWEEN ? AND ?"
            );
            let json: String = sqlx::query_scalar(&sql)
                .bind(range.start)
                .bind(range.end)
                .fetch_one(&mut *tx)
                .await?;
            if json.len() != range.bytes {
                return Err(Error::Archive);
            }
            emit(ArchiveBlock::Rows { table, json: &json })?;
        }
        tx.commit().await?;
        Ok(())
    }
}
