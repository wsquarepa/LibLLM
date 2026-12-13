//! Retention thinning policy for pruning old backup snapshots.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::{Datelike, Duration, IsoWeek, Utc};

use crate::BackupConfig;
use crate::error::{BackupError, Result};
use crate::index::{BackupEntry, BackupIndex, save_index};

/// Returns IDs of entries that should be pruned based on the thinning schedule.
///
/// Thinning tiers (all thresholds measured in days from now):
/// - Age < keep_all_days: keep everything.
/// - keep_all_days <= age < keep_daily_days: keep the most recent entry per calendar day.
/// - keep_daily_days <= age < keep_weekly_days: keep the most recent entry per ISO week.
/// - age >= keep_weekly_days: keep the most recent entry per year-month.
///
/// A diff is restored through its base, so the base of every surviving diff survives too, even
/// when it lost its own period. A base none of whose diffs survive is pruned with them. The newest
/// point always survives, which keeps the only base of an index.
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

    let mut period_winners: HashMap<PeriodKey, &BackupEntry> = HashMap::new();

    for entry in &index.entries {
        let age_date = entry.created_at;

        if age_date >= keep_all_cutoff {
            continue;
        }

        let key = if age_date >= keep_daily_cutoff {
            PeriodKey::Daily(age_date.year(), age_date.ordinal())
        } else if age_date >= keep_weekly_cutoff {
            let iso = age_date.iso_week();
            PeriodKey::Weekly(iso.year(), iso)
        } else {
            PeriodKey::Monthly(age_date.year(), age_date.month())
        };

        period_winners
            .entry(key)
            .and_modify(|winner| {
                if entry.created_at > winner.created_at {
                    *winner = entry;
                }
            })
            .or_insert(entry);
    }

    let kept_by_schedule: HashSet<&str> = index
        .entries
        .iter()
        .filter(|entry| entry.created_at >= keep_all_cutoff)
        .map(|entry| entry.id.as_str())
        .chain(period_winners.values().map(|winner| winner.id.as_str()))
        .collect();
    let kept_bases: HashSet<&str> = index
        .entries
        .iter()
        .filter(|entry| kept_by_schedule.contains(entry.id.as_str()))
        .filter_map(|entry| entry.base_id.as_deref())
        .collect();

    index
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .filter(|id| !kept_by_schedule.contains(id) && !kept_bases.contains(id))
        .map(str::to_string)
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

    /// Midnight-anchored time `days` before today, plus `hour:00`, so a test's points sit on
    /// known calendar days whatever time it runs.
    fn day_ago(days: i64, hour: u32) -> DateTime<Utc> {
        (Utc::now() - Duration::days(days))
            .date_naive()
            .and_hms_opt(hour, 0, 0)
            .unwrap()
            .and_utc()
    }

    #[test]
    fn keeps_base_and_recent_diffs_when_the_base_loses_its_period() {
        let config = default_config();

        // The running chain's base is 10 days old and a later point was made the same day, so
        // the base is not that day's newest. Its diffs from the last week must still restore.
        let mut index = BackupIndex::new();
        index.entries.push(make_entry(
            "older_base",
            BackupType::Base,
            None,
            day_ago(40, 1),
        ));
        index
            .entries
            .push(make_entry("base", BackupType::Base, None, day_ago(10, 1)));
        let mut recent = vec!["same_day"];
        index.entries.push(make_entry(
            "same_day",
            BackupType::Diff,
            Some("base"),
            day_ago(10, 3),
        ));
        for (days, id) in [
            (6, "d6"),
            (5, "d5"),
            (4, "d4"),
            (3, "d3"),
            (2, "d2"),
            (1, "d1"),
        ] {
            recent.push(id);
            index.entries.push(make_entry(
                id,
                BackupType::Diff,
                Some("base"),
                Utc::now() - Duration::days(days),
            ));
        }

        let prunable = compute_prunable_entries(&index, &config);

        assert!(
            !prunable.contains(&"base".to_string()),
            "the base of surviving diffs must survive: {prunable:?}"
        );
        for id in recent {
            assert!(
                !prunable.contains(&id.to_string()),
                "{id} is still wanted: {prunable:?}"
            );
        }
    }

    #[test]
    fn keeps_base_of_surviving_diff() {
        let config = default_config();

        // Both points are in one old month; the diff is the month's newest, so it survives
        // and takes its base with it.
        let base_time = day_ago(200, 1).with_day(15).unwrap();
        let mut index = BackupIndex::new();
        index
            .entries
            .push(make_entry("old_base", BackupType::Base, None, base_time));
        index.entries.push(make_entry(
            "old_diff",
            BackupType::Diff,
            Some("old_base"),
            base_time + Duration::hours(1),
        ));
        index.entries.push(make_entry(
            "new_base",
            BackupType::Base,
            None,
            Utc::now() - Duration::days(1),
        ));

        let prunable = compute_prunable_entries(&index, &config);

        assert!(prunable.is_empty(), "nothing is unwanted: {prunable:?}");
    }

    #[test]
    fn prunes_chain_with_no_surviving_point() {
        let config = default_config();

        // Two chains in one old month: the second chain's diff is the month's newest, so the
        // first chain has no point left to keep and goes whole.
        let first = day_ago(200, 1).with_day(15).unwrap();
        let second = first + Duration::days(1);
        let mut index = BackupIndex::new();
        index
            .entries
            .push(make_entry("base_1", BackupType::Base, None, first));
        index.entries.push(make_entry(
            "diff_1",
            BackupType::Diff,
            Some("base_1"),
            first + Duration::hours(1),
        ));
        index
            .entries
            .push(make_entry("base_2", BackupType::Base, None, second));
        index.entries.push(make_entry(
            "diff_2",
            BackupType::Diff,
            Some("base_2"),
            second + Duration::hours(1),
        ));

        let mut prunable = compute_prunable_entries(&index, &config);
        prunable.sort();

        assert_eq!(prunable, ["base_1", "diff_1"]);
    }

    /// An index of 1 to 20 points a random number of hours apart, over 400 days: each point is
    /// a base with probability 1 in 5, and otherwise a diff of the latest base before it.
    fn random_index(rng: &mut StdRng) -> BackupIndex {
        let count = rng.random_range(1..=20);
        let mut ages_in_hours: Vec<i64> =
            (0..count).map(|_| rng.random_range(0..400 * 24)).collect();
        ages_in_hours.sort_unstable_by(|a, b| b.cmp(a));

        let mut index = BackupIndex::new();
        let mut latest_base: Option<String> = None;
        for (position, age) in ages_in_hours.into_iter().enumerate() {
            let id = format!("p{position}");
            // Half an hour off every whole day keeps each point clear of a tier boundary.
            let created_at = Utc::now() - Duration::hours(age) - Duration::minutes(30);
            let base = match &latest_base {
                Some(base) if rng.random_range(0..5) != 0 => Some(base.clone()),
                _ => None,
            };
            match base {
                Some(base) => {
                    index
                        .entries
                        .push(make_entry(&id, BackupType::Diff, Some(&base), created_at))
                }
                None => {
                    index
                        .entries
                        .push(make_entry(&id, BackupType::Base, None, created_at));
                    latest_base = Some(id);
                }
            }
        }
        index
    }

    #[test]
    fn any_index_keeps_recent_points_the_newest_and_every_kept_diffs_base() {
        let config = default_config();
        let keep_all_cutoff = Utc::now() - Duration::days(i64::from(config.keep_all_days));

        for seed in 0..200 {
            let index = random_index(&mut StdRng::seed_from_u64(seed));
            let prunable: HashSet<String> = compute_prunable_entries(&index, &config)
                .into_iter()
                .collect();
            let kept: Vec<&BackupEntry> = index
                .entries
                .iter()
                .filter(|entry| !prunable.contains(&entry.id))
                .collect();

            for entry in &index.entries {
                if entry.created_at >= keep_all_cutoff {
                    assert!(
                        !prunable.contains(&entry.id),
                        "seed {seed}: {} is inside keep_all_days but was pruned",
                        entry.id
                    );
                }
            }
            for diff in kept.iter().filter(|e| e.entry_type == BackupType::Diff) {
                let base = diff.base_id.as_deref().unwrap();
                assert!(
                    kept.iter().any(|e| e.id == base),
                    "seed {seed}: {} survives without its base {base}",
                    diff.id
                );
            }
            let newest = index.entries.last().unwrap();
            assert!(
                !prunable.contains(&newest.id),
                "seed {seed}: the newest point {} was pruned",
                newest.id
            );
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
