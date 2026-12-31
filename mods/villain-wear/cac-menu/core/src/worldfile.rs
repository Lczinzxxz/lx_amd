//! The file-backed `RecordStore` of the Wardrobe Studio: joins the state machine's plain record
//! (`world_machine::WorldRecord`) to the durable, checksummed, size-bounded file format (`worldrec`).
//!
//! Rules (they are the safety argument):
//! - `save` writes atomically (new file, then rename): the old record survives a failed write.
//! - `load` hands the machine a record ONLY if it was written by an EARLIER run of the game (`boot_id` differs): a
//!   record of this very run is a live session, not a crash. A record of this run is left alone and reported as
//!   absent. A corrupt, truncated or oversized file is an error and is NOT deleted (the caller decides); the
//!   machine then writes nothing to the world.
//! - `has_record` reports presence of ANY record (this run's too), for the single-writer / open-refusal checks only.
//! - `clear` removes the file.
//! The `written_at_ms` the machine stamps must be WALL-clock milliseconds (a boot-relative clock would make a record
//! of a previous run look like it came from the future).

use std::path::PathBuf;

use crate::world::Subject;
use crate::world_machine::{RecordStore, WorldRecord as MachineRecord};
use crate::worldrec::{self, WorldRecord as FileRecord};

pub struct FileRecordStore {
    path: PathBuf,
    /// A random id of this run of the game.
    boot_id: u64,
}

impl FileRecordStore {
    pub fn new(path: PathBuf, boot_id: u64) -> FileRecordStore {
        FileRecordStore { path, boot_id }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

fn to_file(rec: &MachineRecord, boot_id: u64) -> FileRecord {
    FileRecord {
        version: worldrec::VERSION,
        protagonist: rec.subject.protagonist.code(),
        model: rec.subject.model_key,
        environment: rec.environment,
        written_at_ms: rec.written_at_ms,
        boot_id,
        studio_pose: rec.studio_pose,
        original: rec.originals.clone(),
        ledger: rec.ledger.clone(),
    }
}

fn to_machine(rec: FileRecord) -> MachineRecord {
    MachineRecord {
        version: crate::world_machine::RECORD_VERSION,
        subject: Subject { protagonist: crate::models::Protagonist::from_code(rec.protagonist), model_key: rec.model },
        originals: rec.original,
        ledger: rec.ledger,
        environment: rec.environment,
        written_at_ms: rec.written_at_ms,
        studio_pose: rec.studio_pose,
    }
}

impl RecordStore for FileRecordStore {
    fn save(&mut self, rec: &MachineRecord) -> Result<(), String> {
        worldrec::write_atomic(&self.path, &to_file(rec, self.boot_id)).map_err(|e| format!("the restore record could not be written: {e}"))
    }

    fn load(&mut self) -> Result<Option<MachineRecord>, String> {
        match worldrec::read_file(&self.path) {
            Ok(None) => Ok(None),
            Ok(Some(rec)) if rec.boot_id == self.boot_id => Ok(None), // this run's own live session
            Ok(Some(rec)) => Ok(Some(to_machine(rec))),
            Err(e) => Err(format!("the restore record is not readable and was left in place: {e}")),
        }
    }

    /// Presence regardless of boot id (a record of this very run counts): the single-writer check must see it.
    fn has_record(&mut self) -> Result<bool, String> {
        match worldrec::read_file(&self.path) {
            Ok(None) => Ok(false),
            Ok(Some(_)) => Ok(true),
            Err(e) => Err(format!("the restore record is not readable and was left in place: {e}")),
        }
    }

    fn clear(&mut self) -> Result<(), String> {
        worldrec::clear(&self.path).map_err(|e| format!("the restore record could not be removed: {e}"))
    }
}
