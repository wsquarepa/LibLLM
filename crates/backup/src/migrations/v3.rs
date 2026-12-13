use std::path::Path;

use super::{read, record_file, write};
use crate::crypto::unwrap_dek;
use crate::error::{BackupError, Result};
use crate::format::{decode_base_blob, encode_base_blob};
use crate::index::{BackupIndex, BackupType};

/// v2 -> v3: puts the wrapped key of every encrypted chain, which only the index held, into a
/// header ahead of the base file's unchanged payload. A base that has a header got it from the
/// first migration or from a run that was killed.
pub(super) fn migrate(index: &mut BackupIndex, backups_dir: &Path, kek: &[u8; 32]) -> Result<()> {
    for base in &mut index.entries {
        if base.entry_type != BackupType::Base || !base.encrypted {
            continue;
        }
        let mut file = read(backups_dir, base)?;
        let wrapped = base
            .wrapped_dek
            .as_ref()
            .ok_or_else(|| BackupError::MissingWrappedDek {
                id: base.id.clone(),
            })?;
        match decode_base_blob(&file) {
            // The only check there is for an archived chain, whose key `kek` does not open.
            Some((in_header, _)) if in_header == *wrapped => {}
            // The file's new hash is recorded only once the header proves to be the chain's.
            Some((in_header, _)) => {
                if unwrap_dek(&in_header, kek)? != unwrap_dek(wrapped, kek)? {
                    return Err(BackupError::MigrationV3HeaderMismatch {
                        id: base.id.clone(),
                    });
                }
            }
            None => {
                file = encode_base_blob(wrapped, &file)?;
                write(backups_dir, base, &file)?;
            }
        }
        record_file(base, &file);
    }
    Ok(())
}
