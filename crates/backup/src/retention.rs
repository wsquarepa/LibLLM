//! Retention thinning policy for pruning old backup snapshots.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use adamantine_core::config::BackupConfig;
use adamantine_core::text::error_chain;
use chrono::{DateTime, Datelike, Duration, IsoWeek, Utc};

use crate::error::{BackupError, Result};
use crate::index::{BackupEntry, BackupIndex, Point, save_index};
use crate::verify::check_point_file;

/// Returns IDs of entries that should be pruned based on the thinning schedule.
///
/// The schedule chooses among the points whose chain resolves and that `is_usable` accepts (all
/// thresholds measured in days from now):
/// - Age < keep_all_days: keep everything.
/// - keep_all_days <= age < keep_daily_days: keep the most recent entry per calendar day.
/// - keep_daily_days <= age < keep_weekly_days: keep the most recent entry per ISO week.
/// - age >= keep_weekly_days: keep the most recent entry per year-month.
///
/// Every entry in the chain of a chosen entry is kept as well, so a base is pruned only when the
/// schedule chooses neither it nor any diff built on it.
///
/// Any other entry is kept, since a good copy of its file or of its base may be put back, but it
/// never takes a period from a point that can be restored. `is_usable` may read whole files, so it
/// is asked only about points that share their period: any other is kept either way.
fn compute_prunable_entries(
    index: &BackupIndex,
    config: &BackupConfig,
    mut is_usable: impl FnMut(Point<'_>) -> bool,
) -> Vec<String> {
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
    let thinned_period = |created_at: DateTime<Utc>| {
        if created_at >= keep_all_cutoff {
            None
        } else if created_at >= keep_daily_cutoff {
            Some(PeriodKey::Daily(created_at.year(), created_at.ordinal()))
        } else if created_at >= keep_weekly_cutoff {
            let iso = created_at.iso_week();
            Some(PeriodKey::Weekly(iso.year(), iso))
        } else {
            Some(PeriodKey::Monthly(created_at.year(), created_at.month()))
        }
    };

    let mut newest_first: Vec<(&BackupEntry, Option<Point<'_>>)> = index
        .entries
        .iter()
        .map(|entry| (entry, index.point(&entry.id).ok()))
        .collect();
    newest_first.sort_by_key(|(entry, _)| Reverse(entry.created_at));

    let mut points_in_period: HashMap<PeriodKey, usize> = HashMap::new();
    for (entry, _) in newest_first.iter().filter(|(_, point)| point.is_some()) {
        if let Some(period) = thinned_period(entry.created_at) {
            *points_in_period.entry(period).or_default() += 1;
        }
    }

    let mut covered_periods: HashSet<PeriodKey> = HashSet::new();
    let mut kept: HashSet<&str> = HashSet::new();
    for (entry, point) in newest_first {
        let Some(point) = point else {
            kept.insert(&entry.id);
            continue;
        };
        let chosen = match thinned_period(entry.created_at) {
            Some(period) if points_in_period[&period] > 1 => {
                !is_usable(point) || covered_periods.insert(period)
            }
            _ => true,
        };
        if chosen {
            kept.extend(point.entries().map(|needed| needed.id.as_str()));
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
            Err(source) => {
                return Err(BackupError::io("an old backup could not be deleted", &path)(source));
            }
        }
    }
    Ok(())
}

/// Prunes `index` as [`compute_prunable_entries`] says and saves it in `backups_dir`. A point is
/// usable when the files it is restored from hash to what the index recorded. They are read only
/// when something would be pruned if every point were usable. Ceiling: a damaged point is kept, so
/// while others share its period their files are read again at each new point; keeping in the index
/// what was found of a point would end that.
pub(crate) fn run_retention(
    index: BackupIndex,
    config: &BackupConfig,
    backups_dir: &Path,
) -> Result<()> {
    let mut prunable = compute_prunable_entries(&index, config, |_| true);
    if !prunable.is_empty() {
        let mut intact: HashMap<String, bool> = HashMap::new();
        prunable = compute_prunable_entries(&index, config, |point| {
            point.entries().all(|entry| {
                *intact
                    .entry(entry.id.clone())
                    .or_insert_with(|| is_intact(backups_dir, entry))
            })
        });
    }
    apply_prune(index, &prunable, &backups_dir.join("index.json"))
}

fn is_intact(backups_dir: &Path, entry: &BackupEntry) -> bool {
    check_point_file(backups_dir, entry)
        .inspect_err(|error| {
            tracing::warn!(id = %entry.id, error = %error_chain(error), "backup.retention.point_unusable");
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{RngExt, SeedableRng};
    use tempfile::TempDir;

    use crate::index::{BackupType, load_index};

    /// A base when `base_id` is `None`, otherwise a diff.
    fn make_entry(id: &str, base_id: Option<&str>, created_at: DateTime<Utc>) -> BackupEntry {
        let (entry_type, filename) = match base_id {
            None => (BackupType::Base, format!("{id}-base.bak")),
            Some(_) => (BackupType::Diff, format!("{id}-diff.bak")),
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

    /// An index of `(id, base_id, created_at)` points.
    fn index_of(points: &[(&str, Option<&str>, DateTime<Utc>)]) -> BackupIndex {
        let mut index = BackupIndex::new();
        for &(id, base_id, created_at) in points {
            index.entries.push(make_entry(id, base_id, created_at));
        }
        index
    }

    #[test]
    fn prunes_only_points_no_kept_point_needs() {
        let now = Utc::now();
        let days_ago = |days| now - Duration::days(days);
        let at_hour = |days, hour| {
            days_ago(days)
                .date_naive()
                .and_hms_opt(hour, 0, 0)
                .unwrap()
                .and_utc()
        };
        let ten_days_ago = |hour| at_hour(10, hour);
        let monday_before = |days| {
            let day = days_ago(days);
            day - Duration::days(i64::from(day.weekday().num_days_from_monday()))
        };
        let old_month = |day| days_ago(200).with_day(day).unwrap();
        let monday = monday_before(60);

        let cases = [
            (
                "every recent point is kept, several a day included",
                vec![
                    ("first", None, at_hour(3, 1)),
                    ("second", None, at_hour(3, 3)),
                ],
                vec![],
            ),
            (
                "two days of one week each keep a point in the daily tier",
                vec![
                    ("monday", None, monday_before(14)),
                    ("tuesday", None, monday_before(14) + Duration::days(1)),
                ],
                vec![],
            ),
            (
                "two weeks of one month each keep a point in the weekly tier",
                vec![
                    ("tenth", None, days_ago(60).with_day(10).unwrap()),
                    ("twentieth", None, days_ago(60).with_day(20).unwrap()),
                ],
                vec![],
            ),
            (
                "the newest point of a day is kept",
                vec![
                    ("older", None, ten_days_ago(1)),
                    ("newer", None, ten_days_ago(3)),
                ],
                vec!["older"],
            ),
            (
                "the newest point of a week is kept",
                vec![
                    ("monday", None, monday),
                    ("tuesday", None, monday + Duration::days(1)),
                    ("wednesday", None, monday + Duration::days(2)),
                ],
                vec!["monday", "tuesday"],
            ),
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
                let prunable =
                    compute_prunable_entries(&index_of(points), &default_config(), |_| true);
                (rule, prunable, expected)
            })
            .filter(|(_, prunable, expected)| prunable != *expected)
            .collect();
        assert!(wrong.is_empty(), "(rule, pruned, expected): {wrong:#?}");
    }

    #[test]
    fn an_unusable_point_is_kept_with_its_base_and_takes_no_period() {
        let day = (Utc::now() - Duration::days(10)).date_naive();
        let at_hour = |hour| day.and_hms_opt(hour, 0, 0).unwrap().and_utc();
        let index = index_of(&[
            ("oldest", None, at_hour(1)),
            ("base", None, at_hour(2)),
            ("good", None, at_hour(3)),
            ("damaged", Some("base"), at_hour(4)),
        ]);

        let prunable = compute_prunable_entries(&index, &default_config(), |point| {
            point.entry().id != "damaged"
        });

        assert_eq!(prunable, ["oldest"]);
    }

    #[test]
    fn only_points_that_share_a_period_are_checked() {
        let day = |ago| {
            let date = (Utc::now() - Duration::days(ago)).date_naive();
            date.and_hms_opt(12, 0, 0).unwrap().and_utc()
        };
        let index = index_of(&[
            ("alone", None, day(12)),
            ("earlier", None, day(10)),
            ("later", None, day(10) + Duration::hours(1)),
            ("recent", None, day(1)),
        ]);
        let mut checked = Vec::new();

        let prunable = compute_prunable_entries(&index, &default_config(), |point| {
            checked.push(point.entry().id.clone());
            true
        });

        assert_eq!(prunable, ["earlier"]);
        assert_eq!(checked, ["later", "earlier"]);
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
            // Half an hour off the whole day keeps each point clear of a tier boundary.
            let created_at = now - Duration::hours(hours) - Duration::minutes(30);
            index.entries.push(make_entry(
                &format!("p{position}"),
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
            let prunable = compute_prunable_entries(&before, &config, |_| true);
            let mut after = BackupIndex::new();
            let survives = |entry: &&BackupEntry| !prunable.contains(&entry.id);
            after
                .entries
                .extend(before.entries.iter().filter(survives).cloned());
            let restorable = |entry: &&BackupEntry| before.point(&entry.id).is_ok();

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
                    after.point(&kept.id).is_ok(),
                    "seed {seed}: {} lost part of its chain",
                    kept.id
                );
            }
        }
    }

    #[test]
    fn apply_prune_removes_entries_and_the_files_that_exist() {
        let dir = TempDir::new().unwrap();
        let index_path = dir.path().join("index.json");
        let now = Utc::now();
        let index = index_of(&[
            ("missing_file", None, now),
            ("pruned", None, now),
            ("kept", None, now),
        ]);
        let pruned = dir.path().join("pruned-base.bak");
        let kept = dir.path().join("kept-base.bak");
        std::fs::write(&pruned, b"data").unwrap();
        std::fs::write(&kept, b"data").unwrap();

        let prunable = ["missing_file", "pruned"].map(String::from);
        apply_prune(index, &prunable, &index_path).unwrap();

        assert!(!pruned.exists());
        assert!(kept.exists());
        let remaining = load_index(&index_path).unwrap().entries;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "kept");
    }

    #[test]
    fn apply_prune_persists_index_before_trying_to_delete_files() {
        let dir = TempDir::new().unwrap();
        let index_path = dir.path().join("index.json");
        let mut index = BackupIndex::new();
        for id in ["first", "fails", "third"] {
            index.entries.push(make_entry(id, None, Utc::now()));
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

        assert!(matches!(result, Err(BackupError::Io { path, .. }) if path == fails));
        assert!(!first.exists());
        assert!(third.exists());
        assert!(load_index(&index_path).unwrap().entries.is_empty());
    }
}
