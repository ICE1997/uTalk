//! Writes the TypeScript declarations of the types that cross IPC.
//! Run through `pnpm gen:types`, which formats the output and keeps
//! src/types/generated in step; `pnpm check:types` fails when it is stale.
//!
//! List the types a command returns or accepts, or an event carries; ts-rs
//! follows their fields to everything they depend on.
use std::path::PathBuf;
use ts_rs::{Config, TS};

fn export<T: TS + 'static>(cfg: &Config) {
    T::export_all(cfg).unwrap_or_else(|e| panic!("{}: {e}", T::name(cfg)));
}

#[test]
fn export_bindings() {
    let Some(dir) = std::env::var_os("UTALK_TS_OUT") else {
        eprintln!("UTALK_TS_OUT is not set; nothing exported");
        return;
    };
    // IDs and timestamps stay below 2^53; the window treats them as numbers.
    let cfg = Config::new()
        .with_large_int("number")
        .with_out_dir(PathBuf::from(dir));
    export::<crate::error::CommandError>(&cfg);
    export::<crate::security::Info>(&cfg);
    export::<crate::network::Info>(&cfg);
    export::<crate::faces::Faces>(&cfg);
    export::<crate::update::Available>(&cfg);
    export::<utalk_core::scan::Found>(&cfg);
    export::<utalk_storage::journal::Notice>(&cfg);
    export::<utalk_domain::Thread>(&cfg);
    export::<utalk_domain::Page>(&cfg);
    export::<utalk_domain::TransferRecord>(&cfg);
    export::<utalk_domain::Seat>(&cfg);
    export::<utalk_domain::TransferLimits>(&cfg);
    export::<utalk_storage::SearchPage>(&cfg);
    export::<utalk_storage::Search>(&cfg);
    export::<utalk_storage::Change>(&cfg);
    export::<utalk_storage::Profile>(&cfg);
    export::<utalk_storage::Relocated>(&cfg);
    export::<utalk_storage::Relocation>(&cfg);
    export::<utalk_storage::Shake>(&cfg);
    export::<utalk_storage::DirectoryEntry>(&cfg);
    export::<utalk_storage::outbox::Queued>(&cfg);
    export::<utalk_storage::room_text::Task>(&cfg);
    export::<utalk_storage::personal::Phrase>(&cfg);
    export::<utalk_storage::personal::Mark>(&cfg);
    export::<utalk_storage::personal::Marker>(&cfg);
}
