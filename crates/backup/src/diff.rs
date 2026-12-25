//! Binary diff and zstd compression for incremental backup payloads.

use std::collections::HashMap;
use std::io::Read;

use crate::error::{BackupError, Result};

const ZSTD_COMPRESSION_LEVEL: i32 = 3;

/// The three numbers that start each record of a bsdiff patch.
const RECORD_HEADER_BYTES: usize = 3 * size_of::<u64>();

/// Hard ceiling on decompressed backup payload size.
///
/// Covers real SQLite databases comfortably while preventing crafted payloads
/// from exhausting memory via unbounded decompression.
pub const MAX_DECOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

fn payload_error(action: &'static str) -> impl FnOnce(std::io::Error) -> BackupError {
    move |source| BackupError::Payload { action, source }
}

/// Computes a bsdiff patch from `old` to `new`, for [`apply_patch`].
///
/// Two `SQLite` databases with the same page size are matched page by page. Beside the patch, which
/// is about as large as `new`, that takes memory for 1 or 2 percent of their size, where bsdiff's
/// own generator takes 16 times the size of `old`. For any other input the patch holds the whole
/// of `new`.
pub(crate) fn compute_diff(old: &[u8], new: &[u8]) -> Vec<u8> {
    match page_size(old) {
        Some(size) if page_size(new) == Some(size) => {
            write_patch(old, new, size, &matching_pages(old, new, size))
        }
        _ => write_patch(old, new, new.len(), &[None]),
    }
}

/// The page size of the `SQLite` database `database`, or `None` for anything else.
fn page_size(database: &[u8]) -> Option<usize> {
    let header = database.strip_prefix(b"SQLite format 3\0")?;
    let size = match u16::from_be_bytes(*header.first_chunk()?) {
        // The file format's code for the one size that does not fit in the field.
        1 => 65_536,
        size => usize::from(size),
    };
    (size >= 512 && database.len().is_multiple_of(size)).then_some(size)
}

/// `page` without the first 4 bytes, where a page of a long value, such as a picture, has the
/// number of the value's next page. That number changes in every such page when the value moves in
/// the file.
fn content(page: &[u8]) -> &[u8] {
    &page[4..]
}

/// For each page of `new`, the page of `old` to store it as a change of, or `None` to store it
/// whole. That is a page with the same [`content`], if any, else the one next in turn when at
/// least half of its bytes are the same: text that is new compresses better whole than as the
/// change of an unrelated page.
fn matching_pages(old: &[u8], new: &[u8], page_size: usize) -> Vec<Option<usize>> {
    let old_pages: HashMap<&[u8], usize> =
        old.chunks_exact(page_size).map(content).zip(0..).collect();
    let mut following = 0;
    new.chunks_exact(page_size)
        .map(|page| {
            let follower = old.chunks_exact(page_size).nth(following);
            let found = if follower.is_some_and(|old_page| content(old_page) == content(page)) {
                Some(following)
            } else if let Some(&same) = old_pages.get(content(page)) {
                Some(same)
            } else {
                follower
                    .filter(|old_page| is_mostly_same(old_page, page))
                    .map(|_| following)
            };
            following = found.unwrap_or(following) + 1;
            found
        })
        .collect()
}

fn is_mostly_same(old_page: &[u8], page: &[u8]) -> bool {
    let same = old_page.iter().zip(page).filter(|(old, new)| old == new);
    same.count() * 2 >= page.len()
}

/// Writes the patch that makes each page of `new` from the page of `old` that `sources` has for
/// it. A patch is a list of records: the number of bytes to add to as many bytes of the old file,
/// the number of bytes to copy, how far to then move in the old file, and those bytes.
fn write_patch(old: &[u8], new: &[u8], page_size: usize, sources: &[Option<usize>]) -> Vec<u8> {
    let mut patch = Vec::with_capacity(new.len() + RECORD_HEADER_BYTES * (sources.len() + 1));
    let mut old_page = 0;
    let mut page = 0;
    while page < sources.len() {
        let rest = &sources[page..];
        let changed = rest
            .iter()
            .zip(old_page..)
            .take_while(|&(source, expected)| *source == Some(expected))
            .count();
        let whole = rest[changed..]
            .iter()
            .take_while(|source| source.is_none())
            .count();
        let after_changed = old_page + changed;
        let next = rest
            .get(changed + whole)
            .copied()
            .flatten()
            .unwrap_or(after_changed);

        let start = page * page_size;
        let (changed_bytes, whole_bytes) =
            new[start..start + (changed + whole) * page_size].split_at(changed * page_size);
        patch.extend((changed_bytes.len() as u64).to_le_bytes());
        patch.extend((whole_bytes.len() as u64).to_le_bytes());
        patch.extend(move_bytes(after_changed * page_size, next * page_size));
        patch.extend(
            changed_bytes
                .iter()
                .zip(&old[old_page * page_size..])
                .map(|(new, old)| new.wrapping_sub(*old)),
        );
        patch.extend_from_slice(whole_bytes);

        old_page = next;
        page += changed + whole;
    }
    patch
}

/// A move in the old file as a patch has it: the distance, with the highest bit set for a move
/// back.
fn move_bytes(from: usize, to: usize) -> [u8; 8] {
    let back = if to < from { 1 << 63 } else { 0 };
    (from.abs_diff(to) as u64 | back).to_le_bytes()
}

/// Applies a bsdiff patch to `old`, producing the reconstructed `new` content.
pub(crate) fn apply_patch(old: &[u8], patch: &[u8]) -> Result<Vec<u8>> {
    let mut cursor = std::io::Cursor::new(patch);
    // A patch is never shorter than what it makes.
    let mut output = Vec::with_capacity(patch.len());
    bsdiff::patch(old, &mut cursor, &mut output).map_err(payload_error(
        "failed to apply the changes to the full backup",
    ))?;
    Ok(output)
}

/// Checks that `compressed_patch`, as it is to be stored, makes `new` from `old` the way a restore
/// does that accepts at most `cap` decompressed bytes. Errors with [`BackupError::DiffMismatch`]
/// when it makes something else, with [`BackupError::DecompressTooLarge`] when it is larger than
/// `cap`, and as [`apply_patch`] does.
pub(crate) fn check_patch(old: &[u8], compressed_patch: &[u8], new: &[u8], cap: u64) -> Result<()> {
    if apply_patch(old, &decompress_with_cap(compressed_patch, cap)?)? == new {
        Ok(())
    } else {
        Err(BackupError::DiffMismatch)
    }
}

/// Compresses data with zstd at the default backup compression level (3).
pub fn compress(data: &[u8]) -> Result<Vec<u8>> {
    let compressed = zstd::encode_all(data, ZSTD_COMPRESSION_LEVEL)
        .map_err(payload_error("failed to compress the backup"))?;
    Ok(compressed)
}

/// Whether `data` starts as what [`compress`] returns does. The rest may still be damaged.
pub(crate) fn is_compressed(data: &[u8]) -> bool {
    data.starts_with(&zstd::zstd_safe::MAGICNUMBER.to_le_bytes())
}

/// Decompresses zstd-compressed data back to its original form.
///
/// Rejects payloads that decompress beyond `MAX_DECOMPRESSED_BYTES` to prevent
/// zip-bomb attacks via crafted backup entries.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    decompress_with_cap(data, MAX_DECOMPRESSED_BYTES)
}

fn decompress_with_cap(data: &[u8], cap: u64) -> Result<Vec<u8>> {
    let mut decoder = zstd::stream::Decoder::new(data)
        .map_err(payload_error("failed to start decompressing the backup"))?;
    let mut out = Vec::new();
    let read = (&mut decoder)
        .take(cap + 1)
        .read_to_end(&mut out)
        .map_err(payload_error("failed to decompress the backup"))?;
    if read as u64 > cap {
        return Err(BackupError::DecompressTooLarge { cap });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_and_patch_round_trip() {
        let old = b"hello world, this is the old content with some data";
        let new = b"hello world, this is the new content with some data";

        let patch = compute_diff(old, new);
        let restored = apply_patch(old, &patch).unwrap();

        assert_eq!(restored, new);
    }

    #[test]
    fn diff_identical_inputs_produces_small_patch() {
        let data: Vec<u8> = (0u8..=255).cycle().take(10_000).collect();

        let patch = compute_diff(&data, &data);
        let compressed_patch = compress(&patch).unwrap();

        assert!(compressed_patch.len() < data.len() / 2);
    }

    /// A database of `pages`, each filled with its number, after a header page.
    fn database(page_size: u16, pages: &[u8]) -> Vec<u8> {
        let mut database = b"SQLite format 3\0".to_vec();
        database.extend(page_size.to_be_bytes());
        database.resize(usize::from(page_size), 0);
        for &page in pages {
            database.extend(std::iter::repeat_n(page, usize::from(page_size)));
        }
        database
    }

    #[test]
    fn a_patch_rebuilds_pages_that_moved_changed_or_went() {
        let old = database(512, &[1, 2, 3, 4, 4, 5]);
        let mut half_changed = database(512, &[1, 2, 3, 4, 4, 5]);
        half_changed[1000..1300].fill(9);
        for new in [
            database(512, &[5, 4, 3, 2, 1, 1]),
            database(512, &[9, 1, 2, 8, 8, 5, 7]),
            database(512, &[3]),
            database(512, &[]),
            database(1024, &[1, 2, 3]),
            half_changed,
            b"not a database".to_vec(),
            Vec::new(),
        ] {
            for (old, new) in [(&old, &new), (&new, &old)] {
                assert_eq!(&apply_patch(old, &compute_diff(old, new)).unwrap(), new);
            }
        }
    }

    #[test]
    fn a_patch_that_makes_something_else_is_refused() {
        let (old, new) = (database(512, &[1, 2]), database(512, &[1, 2, 3]));
        let patch = compute_diff(&old, &new);
        check_patch(
            &old,
            &compress(&patch).unwrap(),
            &new,
            MAX_DECOMPRESSED_BYTES,
        )
        .unwrap();

        let mut wrong = patch;
        *wrong.last_mut().unwrap() ^= 1;
        let refused = check_patch(
            &old,
            &compress(&wrong).unwrap(),
            &new,
            MAX_DECOMPRESSED_BYTES,
        );
        assert!(matches!(refused, Err(BackupError::DiffMismatch)));
    }

    #[test]
    fn compress_decompress_round_trip() {
        let original = b"some data to compress and decompress";

        let compressed = compress(original).unwrap();
        let decompressed = decompress(&compressed).unwrap();

        assert_eq!(decompressed, original);
    }

    #[test]
    fn decompress_rejects_payload_exceeding_cap() {
        let repetitive: Vec<u8> = b"aaaaaaaaaaaaaaaa"
            .iter()
            .cycle()
            .take(1_024)
            .copied()
            .collect();
        let compressed = compress(&repetitive).unwrap();

        let result = decompress_with_cap(&compressed, 512);

        assert!(result.is_err());
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("holds more than"), "unexpected error: {msg}");
    }
}
