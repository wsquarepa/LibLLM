//! Retention thinning policy for pruning old backup snapshots.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::Path;

use chrono::{Datelike, Duration, IsoWeek, Utc};

use crate::BackupConfig;
use crate::error::{BackupError, Result};
use crate::index::{BackupEntry, BackupIndex, save_index};

/// Returns IDs of entries that should be pruned based on the thinning schedule.
///
/// The schedule chooses among the entries whose chain resolves (all thresholds measured in days
/// from now):
/// - Age < keep_all_days: keep everything.
/// - keep_all_days <= age < keep_daily_days: keep the most recent entry per calendar day.
/// - keep_daily_days <= age < keep_weekly_days: keep the most recent entry per ISO week.
/// - age >= keep_weekly_days: keep the most recent entry per year-month.
///
/// Every entry in the chain of a chosen entry is kept as well, so a base is pruned only when the
/// schedule chooses neither it nor any diff built on it.
///
/// An entry whose chain does not resolve is kept, since its base may still be recovered, but it
/// never takes a period from an entry that can be restored.
pub fn compute_prunable_entries(index: &BackupIndex, config: &BackupConfig) -> Vec<String> {
    let now = Utc::now();
    let keep_all_cutoff = now - Duration::days(config.keep_all_days as i64);
    let keep_daily_cutoff = now - Duration::days(config.keep_daily_days as i64);
    let keep_weekly_cutoff = now - Duration::days(config.keep_weekly_days as i64);

    #[derive(PartialEq, Eq, Hash)]
    enum PeriodKey {
        Daily(i32, u32),      // (year, ordinal day)
        Weekly(i32, IsoWeek), // (iso_year, iso_week)
        Monthly(i32, u32),    // (year, month)
    }

    let mut newest_first: Vec<&BackupEntry> = index.entries.iter().collect();
    newest_first.sort_by_key(|entry| Reverse(entry.created_at));

    let mut covered_periods: HashSet<PeriodKey> = HashSet::new();
    let mut kept: HashSet<&str> = HashSet::new();
    for entry in newest_first {
        let Ok(chain) = index.chain_to(&entry.id) else {
            kept.insert(&entry.id);
            continue;
        };

        let created_at = entry.created_at;
        let chosen = if created_at >= keep_all_cutoff {
            true
        } else if created_at >= keep_daily_cutoff {
            covered_periods.insert(PeriodKey::Daily(created_at.year(), created_at.ordinal()))
        } else if created_at >= keep_weekly_cutoff {
            let iso = created_at.iso_week();
            covered_periods.insert(PeriodKey::Weekly(iso.year(), iso))
        } else {
            covered_periods.insert(PeriodKey::Monthly(created_at.year(), created_at.month()))
        };
        if chosen {
            kept.extend(chain.iter().map(|link| link.id.as_str()));
        }
    }

    index
        .entries
        .iter()
        .filter(|entry| !kept.contains(entry.id.as_str()))
        .map(|entry| entry.id.clone())
        .collect()
}

/// Saves the index before unlinking files so an interrupted pass can only leave orphans.
fn apply_prune(mut index: BackupIndex, prunable_ids: &[String], index_path: &Path) -> Result<()> {
    let id_set: HashSet<&str> = prunable_ids.iter().map(String::as_str).collect();
    let mut prunable_files = Vec::new();
    index.entries.retain(|entry| {
        if id_set.contains(entry.id.as_str()) {
            prunable_files.push(index_path.with_file_name(&entry.filename));
            false
        } else {
            true
        }
    });
    save_index(index_path, &index)?;

    for path in prunable_files {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(BackupError::DeleteBackupFile { path, source }),
        }
    }
    Ok(())
}

pub(crate) fn run_retention(
    index: BackupIndex,
    config: &BackupConfig,
    index_path: &Path,
) -> Result<()> {
    let prunable = compute_prunable_entries(&index, config);
    apply_prune(index, &prunable, index_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Duration, Utc};
    use rand::rngs::StdRng;
    use rand::{RngExt, SeedableRng};
    use tempfile::TempDir;

    use crate::index::{BackupType, load_index};

    fn make_entry(
        id: &str,
        entry_type: BackupType,
        base_id: Option<&str>,
        created_at: DateTime<Utc>,
    ) -> BackupEntry {
        let filename = match entry_type {
            BackupType::Base => format!("{id}-base.bak"),
            BackupType::Diff => format!("{id}-diff.bak"),
        };
        BackupEntry {
            id: id.to_string(),
            entry_type,
            filename,
            base_id: base_id.map(str::to_string),
            plaintext_hash: "aabb".to_string(),
            file_hash: "ccdd".to_string(),
            plaintext_size: 1024,
            stored_size: 512,
            encrypted: false,
            created_at,
            wrapped_dek: None,
            kek_fingerprint: None,
        }
    }

    fn default_config() -> BackupConfig {
        BackupConfig {
            enabled: true,
            keep_all_days: 7,
            keep_daily_days: 30,
            keep_weekly_days: 90,
            rebase_threshold_percent: 50,
            rebase_hard_ceiling: 10,
        }
    }

    #[test]
    fn keeps_all_recent_backups() {
        let config = default_config();
        let now = Utc::now();

        let mut index = BackupIndex::new();
        // Two base entries within keep_all_days -- neither should be pruned.
        index.entries.push(make_entry(
            "b1",
            BackupType::Base,
            None,
            now - Duration::days(1),
        ));
        index.entries.push(make_entry(
            "b2",
            BackupType::Base,
            None,
            now - Duration::hours(6),
        ));

        let prunable = compute_prunable_entries(&index, &config);
        assert!(
            prunable.is_empty(),
            "recent entries should not be pruned: {prunable:?}"
        );
    }

    #[test]
    fn thins_daily_tier() {
        let config = default_config();
        let now = Utc::now();

        let day_15_ago = (now - Duration::days(15))
            .date_naive()
            .and_hms_opt(1, 0, 0)
            .unwrap()
            .and_utc();
        let day_15_ago_later = day_15_ago + Duration::hours(2);

        let mut index = BackupIndex::new();
        // Older entry on that day.
        index
            .entries
            .push(make_entry("older", BackupType::Base, None, day_15_ago));
        // More recent entry on the same day -- this should survive.
        index.entries.push(make_entry(
            "newer",
            BackupType::Base,
            None,
            day_15_ago_later,
        ));

        let prunable = compute_prunable_entries(&index, &config);
        assert!(
            prunable.contains(&"older".to_string()),
            "older same-day entry should be pruned"
        );
        assert!(
            !prunable.contains(&"newer".to_string()),
            "newer same-day entry should survive"
        );
    }

    #[test]
    fn thins_weekly_tier() {
        let config = default_config();
        let now = Utc::now();

        // Three entries in the same ISO week, in the weekly tier (between keep_daily and keep_weekly).
        // Pick a Monday in that range so all three days fall in the same ISO week.
        let week_base = now - Duration::days(60);
        // Find the Monday of that week.
        let weekday_offset = week_base.weekday().num_days_from_monday() as i64;
        let monday = week_base - Duration::days(weekday_offset);

        let e1 = monday;
        let e2 = monday + Duration::days(1);
        let e3 = monday + Duration::days(2);

        let mut index = BackupIndex::new();
        index
            .entries
            .push(make_entry("e1", BackupType::Base, None, e1));
        index
            .entries
            .push(make_entry("e2", BackupType::Base, None, e2));
        index
            .entries
            .push(make_entry("e3", BackupType::Base, None, e3));

        let prunable = compute_prunable_entries(&index, &config);

        assert!(prunable.contains(&"e1".to_string()), "e1 should be pruned");
        assert!(prunable.contains(&"e2".to_string()), "e2 should be pruned");
        assert!(
            !prunable.contains(&"e3".to_string()),
            "e3 (most recent) should survive"
        );
    }

    #[test]
    fn never_prunes_sole_base() {
        let config = default_config();
        let now = Utc::now();

        // Single base entry that is very old -- should be protected.
        let ancient = now - Duration::days(365);

        let mut index = BackupIndex::new();
        index
            .entries
            .push(make_entry("sole_base", BackupType::Base, None, ancient));

        let prunable = compute_prunable_entries(&index, &config);
        assert!(
            !prunable.contains(&"sole_base".to_string()),
            "sole base must never be pruned"
        );
    }

    /// An index of `(id, base_id, created_at)` points; one without a `base_id` is a base.
    fn index_of(points: &[(&str, Option<&str>, DateTime<Utc>)]) -> BackupIndex {
        let mut index = BackupIndex::new();
        for &(id, base_id, created_at) in points {
            let entry_type = match base_id {
                Some(_) => BackupType::Diff,
                None => BackupType::Base,
            };
            index
                .entries
                .push(make_entry(id, entry_type, base_id, created_at));
        }
        index
    }

    #[test]
    fn prunes_only_points_no_kept_point_needs() {
        let now = Utc::now();
        let days_ago = |days| now - Duration::days(days);
        let ten_days_ago = |hour| {
            days_ago(10)
                .date_naive()
                .and_hms_opt(hour, 0, 0)
                .unwrap()
                .and_utc()
        };
        let old_month = |day| days_ago(200).with_day(day).unwrap();

        let cases = [
            (
                "a base that lost its day is kept for its diffs",
                vec![
                    ("older_base", None, days_ago(40)),
                    ("base", None, ten_days_ago(1)),
                    ("same_day", Some("base"), ten_days_ago(3)),
                    ("d6", Some("base"), days_ago(6)),
                    ("d5", Some("base"), days_ago(5)),
                    ("d4", Some("base"), days_ago(4)),
                    ("d3", Some("base"), days_ago(3)),
                    ("d2", Some("base"), days_ago(2)),
                    ("d1", Some("base"), days_ago(1)),
                ],
                vec![],
            ),
            (
                "a chain with no kept point goes whole",
                vec![
                    ("base_1", None, old_month(10)),
                    ("diff_1", Some("base_1"), old_month(11)),
                    ("base_2", None, old_month(12)),
                    ("diff_2", Some("base_2"), old_month(13)),
                ],
                vec!["base_1", "diff_1"],
            ),
            (
                "every link of a kept point's chain is kept",
                vec![
                    ("base", None, ten_days_ago(1)),
                    ("middle", Some("base"), ten_days_ago(2)),
                    ("tip", Some("middle"), ten_days_ago(3)),
                ],
                vec![],
            ),
            (
                "a diff without its base does not displace a restorable point",
                vec![
                    ("base", None, ten_days_ago(1)),
                    ("broken", Some("missing"), ten_days_ago(3)),
                    ("new_base", None, days_ago(2)),
                    ("new_diff", Some("new_base"), days_ago(1)),
                ],
                vec![],
            ),
            (
                "a diff without its base does not displace the only base",
                vec![
                    ("base", None, ten_days_ago(1)),
                    ("broken", Some("missing"), ten_days_ago(3)),
                ],
                vec![],
            ),
        ];

        let wrong: Vec<_> = cases
            .iter()
            .map(|(rule, points, expected)| {
                let prunable = compute_prunable_entries(&index_of(points), &default_config());
                (rule, prunable, expected)
            })
            .filter(|(_, prunable, expected)| prunable != *expected)
            .collect();
        assert!(wrong.is_empty(), "(rule, pruned, expected): {wrong:#?}");
    }

    /// 1 to 20 points over 400 days, oldest first. About 1 in 5 is a base, 1 in 10 a diff whose
    /// base is missing, and the rest diffs of any earlier point.
    fn random_index(rng: &mut StdRng) -> BackupIndex {
        let now = Utc::now();
        let mut hours_ago: Vec<i64> = (0..rng.random_range(1..=20))
            .map(|_| rng.random_range(0..400 * 24))
            .collect();
        hours_ago.sort_unstable_by(|a, b| b.cmp(a));

        let mut index = BackupIndex::new();
        for (position, hours) in hours_ago.into_iter().enumerate() {
            let base_id = match rng.random_range(0..10) {
                0 => Some("missing".to_string()),
                1 | 2 => None,
                _ if position == 0 => None,
                _ => Some(format!("p{}", rng.random_range(0..position))),
            };
            let entry_type = match base_id {
                Some(_) => BackupType::Diff,
                None => BackupType::Base,
            };
            // Half an hour off the whole day keeps each point clear of a tier boundary.
            let created_at = now - Duration::hours(hours) - Duration::minutes(30);
            index.entries.push(make_entry(
                &format!("p{position}"),
                entry_type,
                base_id.as_deref(),
                created_at,
            ));
        }
        index
    }

    #[test]
    fn any_index_keeps_recent_and_newest_points_and_stays_restorable() {
        let config = default_config();
        let keep_all_cutoff = Utc::now() - Duration::days(i64::from(config.keep_all_days));

        for seed in 0..200 {
            let before = random_index(&mut StdRng::seed_from_u64(seed));
            let prunable = compute_prunable_entries(&before, &config);
            let mut after = BackupIndex::new();
            let survives = |entry: &&BackupEntry| !prunable.contains(&entry.id);
            after
                .entries
                .extend(before.entries.iter().filter(survives).cloned());
            let restorable = |entry: &&BackupEntry| before.chain_to(&entry.id).is_ok();

            let recent = before
                .entries
                .iter()
                .filter(|entry| entry.created_at >= keep_all_cutoff);
            let newest = before.entries.last();
            let newest_restorable = before.entries.iter().rev().find(restorable);
            for wanted in recent.chain(newest).chain(newest_restorable) {
                assert!(
                    after.find_entry(&wanted.id).is_some(),
                    "seed {seed}: {} was pruned",
                    wanted.id
                );
            }
            for kept in after.entries.iter().filter(restorable) {
                assert!(
                    after.chain_to(&kept.id).is_ok(),
                    "seed {seed}: {} lost part of its chain",
                    kept.id
                );
            }
        }
    }

    #[test]
    fn apply_prune_removes_files_and_entries() {
        let dir = TempDir::new().unwrap();
        let backups_dir = dir.path();
        let config = default_config();
        let now = Utc::now();

        // Place both old entries in the same month within the monthly tier so old_base loses
        // the period election to old_base_newer and becomes prunable. Anchor to day 15 so the
        // +1d neighbor never crosses a month boundary regardless of when the test runs.
        let old_base_time = (now - Duration::days(200))
            .date_naive()
            .with_day(15)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap()
            .and_utc();
        let old_base_newer_time = old_base_time + Duration::days(1);
        // new_base is in the keep-all tier.
        let new_time = now - Duration::days(1);

        let mut index = BackupIndex::new();
        index.entries.push(make_entry(
            "old_base",
            BackupType::Base,
            None,
            old_base_time,
        ));
        index.entries.push(make_entry(
            "old_base_newer",
            BackupType::Base,
            None,
            old_base_newer_time,
        ));
        index
            .entries
            .push(make_entry("new_base", BackupType::Base, None, new_time));

        // Write dummy files to disk.
        std::fs::write(backups_dir.join("old_base-base.bak"), b"data").unwrap();
        std::fs::write(backups_dir.join("old_base_newer-base.bak"), b"data").unwrap();
        std::fs::write(backups_dir.join("new_base-base.bak"), b"data").unwrap();

        let prunable = compute_prunable_entries(&index, &config);
        assert!(
            prunable.contains(&"old_base".to_string()),
            "old_base should be prunable"
        );
        assert!(
            !prunable.contains(&"old_base_newer".to_string()),
            "old_base_newer should survive as monthly winner"
        );
        assert!(
            !prunable.contains(&"new_base".to_string()),
            "new_base should survive (keep-all tier)"
        );

        let index_path = backups_dir.join("index.json");
        apply_prune(index, &prunable, &index_path).unwrap();
        let index = load_index(&index_path).unwrap();

        assert!(
            !backups_dir.join("old_base-base.bak").exists(),
            "old file should be deleted"
        );
        assert!(
            backups_dir.join("old_base_newer-base.bak").exists(),
            "monthly winner file should remain"
        );
        assert!(
            backups_dir.join("new_base-base.bak").exists(),
            "new file should remain"
        );
        assert_eq!(index.entries.len(), 2);
        let remaining_ids: Vec<&str> = index.entries.iter().map(|e| e.id.as_str()).collect();
        assert!(
            remaining_ids.contains(&"old_base_newer"),
            "old_base_newer must remain in index"
        );
        assert!(
            remaining_ids.contains(&"new_base"),
            "new_base must remain in index"
        );
    }

    #[test]
    fn apply_prune_persists_index_before_trying_to_delete_files() {
        let dir = TempDir::new().unwrap();
        let index_path = dir.path().join("index.json");
        let mut index = BackupIndex::new();
        for id in ["first", "fails", "third"] {
            index
                .entries
                .push(make_entry(id, BackupType::Base, None, Utc::now()));
        }
        save_index(&index_path, &index).unwrap();

        let first = dir.path().join("first-base.bak");
        let fails = dir.path().join("fails-base.bak");
        let third = dir.path().join("third-base.bak");
        std::fs::write(&first, b"data").unwrap();
        std::fs::create_dir(&fails).unwrap();
        std::fs::write(&third, b"data").unwrap();

        let prunable = ["first", "fails", "third"].map(String::from);
        let result = apply_prune(index, &prunable, &index_path);

        assert!(matches!(result, Err(BackupError::DeleteBackupFile { path, .. }) if path == fails));
        assert!(!first.exists());
        assert!(third.exists());
        assert!(load_index(&index_path).unwrap().entries.is_empty());
    }

    #[test]
    fn apply_prune_tolerates_missing_files() {
        let dir = TempDir::new().unwrap();
        let backups_dir = dir.path();
        let config = default_config();
        let now = Utc::now();

        // Same time-placement strategy as apply_prune_removes_files_and_entries:
        // anchor to day 15 so the +1d neighbor never crosses a month boundary.
        let old_base_time = (now - Duration::days(200))
            .date_naive()
            .with_day(15)
            .unwrap()
            .and_hms_opt(1, 0, 0)
            .unwrap()
            .and_utc();
        let old_base_newer_time = old_base_time + Duration::days(1);
        let new_time = now - Duration::days(1);

        let mut index = BackupIndex::new();
        index.entries.push(make_entry(
            "old_base",
            BackupType::Base,
            None,
            old_base_time,
        ));
        index.entries.push(make_entry(
            "old_base_newer",
            BackupType::Base,
            None,
            old_base_newer_time,
        ));
        index
            .entries
            .push(make_entry("new_base", BackupType::Base, None, new_time));

        // Write both non-prunable files to disk; intentionally omit old_base's file.
        std::fs::write(backups_dir.join("old_base_newer-base.bak"), b"data").unwrap();
        std::fs::write(backups_dir.join("new_base-base.bak"), b"data").unwrap();

        let prunable = compute_prunable_entries(&index, &config);
        assert!(
            prunable.contains(&"old_base".to_string()),
            "old_base must be in prunable set for this test to be meaningful"
        );

        // apply_prune must succeed even though old_base's backing file does not exist.
        let index_path = backups_dir.join("index.json");
        apply_prune(index, &prunable, &index_path).unwrap();
        let index = load_index(&index_path).unwrap();

        // The surviving file remains intact.
        assert!(
            backups_dir.join("old_base_newer-base.bak").exists(),
            "monthly winner file should remain"
        );
        assert!(
            backups_dir.join("new_base-base.bak").exists(),
            "new file should remain"
        );

        // Both prunable entries are removed from the index even though one had no file.
        assert_eq!(index.entries.len(), 2);
        let remaining_ids: Vec<&str> = index.entries.iter().map(|e| e.id.as_str()).collect();
        assert!(
            !remaining_ids.contains(&"old_base"),
            "old_base must be removed from index"
        );
        assert!(
            remaining_ids.contains(&"old_base_newer"),
            "old_base_newer must remain in index"
        );
        assert!(
            remaining_ids.contains(&"new_base"),
            "new_base must remain in index"
        );
    }
}
