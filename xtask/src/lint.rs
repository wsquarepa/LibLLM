//! Repository rules that rustc and clippy cannot check: the crate dependency graph, manifest
//! conventions, where unsafe code and process-global state may live, and the test-binary layout.
//! Each finding is a line naming the file and the rule it breaks.

use std::fs;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

const PACKAGE_PREFIX: &str = "adamantine-";

/// The workspace crates each crate may depend on. Dependencies flow inward to core, and the
/// two binaries' crates are the only ones that reach diagnostics. A crate may also name itself
/// as a dev-dependency to switch on its own `test-support` feature.
const ALLOWED_WORKSPACE_DEPS: &[(&str, &[&str])] = &[
    ("adamantine-core", &[]),
    ("adamantine-config", &["adamantine-core"]),
    ("adamantine-storage", &["adamantine-core"]),
    ("adamantine-protocol", &["adamantine-core"]),
    ("adamantine-backup", &["adamantine-core"]),
    ("adamantine-diagnostics", &["adamantine-core"]),
    (
        "adamantine-app",
        &[
            "adamantine-core",
            "adamantine-config",
            "adamantine-storage",
            "adamantine-protocol",
            "adamantine-backup",
        ],
    ),
    ("adamantine-cli", &ANY_LIBRARY),
    ("adamantine-gui", &ANY_LIBRARY),
];

const ANY_LIBRARY: [&str; 7] = [
    "adamantine-core",
    "adamantine-config",
    "adamantine-storage",
    "adamantine-protocol",
    "adamantine-backup",
    "adamantine-diagnostics",
    "adamantine-app",
];

/// External crates that imply infrastructure (a runtime, HTTP, a database, OS services or
/// system introspection), none of which the pure domain crate may pull in.
const CORE_FORBIDDEN_DEPS: &[&str] = &[
    "futures-util",
    "interprocess",
    "keyring",
    "notify",
    "reqwest",
    "rusqlite",
    "sysinfo",
    "tokio",
    "tracing-subscriber",
    "zbus",
];

/// The crates that are process boundaries and so may use `anyhow` outside their tests;
/// library crates return typed errors.
const ANYHOW_ALLOWED: &[&str] = &["adamantine-cli", "adamantine-gui"];

/// Source tokens that mean process-global state or an environment read, which core must not
/// hold or do.
const CORE_FORBIDDEN_TOKENS: &[&str] = &[
    "thread_local!",
    "static mut",
    "OnceLock",
    "LazyLock",
    "env::var",
];

/// Type names whose presence in a `static` declaration means the static holds state that can
/// change while the process runs, rather than constant data computed at most once.
const STATE_TYPES: &[&str] = &[
    "Mutex", "RwLock", "OnceLock", "OnceCell", "Atomic", "Cell<", "Condvar",
];

/// The files outside core allowed to declare a stateful `static`, each with why the state it
/// guards is process-wide. Anything else keeps its state in an owner passed explicitly.
const SANCTIONED_GLOBALS: &[(&str, &str)] = &[
    (
        "crates/config/src/lib.rs",
        "the data-directory override and the config write lock serve the whole process",
    ),
    (
        "crates/diagnostics/src/lib.rs",
        "the tracing subscriber is installed once per process",
    ),
    (
        "crates/protocol/src/crypto_provider.rs",
        "rustls takes one default crypto provider per process",
    ),
    (
        "crates/storage/src/db/mod.rs",
        "SQLCipher's log callback is set once per process",
    ),
    (
        "crates/storage/src/db/export.rs",
        "the export holds, compiled only for tests, reach a worker thread the test cannot hand \
         anything to",
    ),
    (
        "crates/backup/src/kill_point.rs",
        "a test-only recording of a directory's states, made on the test's thread",
    ),
    (
        "crates/gui/src/code_highlighter.rs",
        "a test-only count of highlighters built on the test's thread",
    ),
];

/// The only directory whose module declarations may `#[expect(unsafe_code)]`: the OS
/// re-authentication shells, whose platform bindings expose only `unsafe fn`s.
const UNSAFE_ALLOWED_DIR: &str = "crates/app/src/os_reauth/";

/// Grab-bag module names that say nothing about what they own.
const VAGUE_MODULE_NAMES: &[&str] = &["util", "utils", "common", "helper", "helpers", "misc"];

/// Top-level `tests/*.rs` files allowed per crate, for crates whose integration tests share one
/// binary because each GPUI or CLI test binary is expensive to link. A new test goes in a module
/// of `tests/integration/` (CLI) or `tests/root_view/` (GUI) instead.
const ALLOWED_TOP_LEVEL_TESTS: &[(&str, &[&str])] =
    &[("crates/cli", &[]), ("crates/gui", &["signal_quit.rs"])];

/// Runs every check against the workspace at `root` and fails with one line per finding.
pub(crate) fn lint(root: &Path) -> Result<(), String> {
    let mut findings = Vec::new();
    for crate_dir in member_dirs(root)? {
        let manifest_path = crate_dir.join("Cargo.toml");
        let manifest = read_manifest(&manifest_path)?;
        findings.extend(
            manifest_findings(&manifest)
                .into_iter()
                .map(|finding| format!("{}: {finding}", relative(root, &manifest_path))),
        );
        // xtask's own sources quote the forbidden patterns they search for.
        let sources = if crate_dir.ends_with("xtask") {
            Vec::new()
        } else {
            rust_files(&crate_dir.join("src"))?
        };
        for path in sources {
            let text = fs::read_to_string(&path)
                .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
            let rel = relative(root, &path);
            findings.extend(
                source_findings(&rel, &text)
                    .into_iter()
                    .map(|finding| format!("{rel}: {finding}")),
            );
        }
        let crate_rel = relative(root, &crate_dir);
        let top_level_tests = top_level_test_files(&crate_dir.join("tests"))?;
        findings.extend(test_layout_findings(&crate_rel, &top_level_tests));
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} repository rule violation(s):\n{}",
            findings.len(),
            findings.join("\n")
        ))
    }
}

/// Findings for one member manifest: the package prefix, workspace lint inheritance, workspace
/// dependency versions, and the allowed dependency graph.
fn manifest_findings(manifest: &Table) -> Vec<String> {
    let Some(name) = manifest
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(Value::as_str)
    else {
        return vec!["has no [package] name".to_owned()];
    };
    let mut findings = Vec::new();
    if manifest
        .get("lints")
        .and_then(|lints| lints.get("workspace"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        findings
            .push("must inherit the workspace lints with `[lints] workspace = true`".to_owned());
    }
    for (table, dep, spec) in dependencies(manifest) {
        let inherits = spec
            .as_table()
            .and_then(|spec| spec.get("workspace"))
            .and_then(Value::as_bool)
            == Some(true);
        if !inherits {
            findings.push(format!(
                "[{table}] `{dep}` must use `workspace = true`; declare its version in the root \
                 [workspace.dependencies]"
            ));
        }
    }
    if name == "xtask" {
        return findings;
    }
    if !name.starts_with(PACKAGE_PREFIX) {
        findings.push(format!(
            "package `{name}` must be named `{PACKAGE_PREFIX}<name>`"
        ));
    }
    let Some(allowed) = ALLOWED_WORKSPACE_DEPS
        .iter()
        .find(|(crate_name, _)| *crate_name == name)
        .map(|(_, allowed)| *allowed)
    else {
        findings.push(format!(
            "`{name}` is not in xtask's ALLOWED_WORKSPACE_DEPS; add it with the crates it may \
             depend on"
        ));
        return findings;
    };
    for (table, dep, _) in dependencies(manifest) {
        let is_self_for_features = table.ends_with("dev-dependencies") && dep == name;
        if dep.starts_with(PACKAGE_PREFIX) && !allowed.contains(&dep) && !is_self_for_features {
            findings.push(format!(
                "[{table}] `{name}` must not depend on `{dep}` (allowed: {allowed:?})"
            ));
        }
        if dep == "anyhow"
            && !table.ends_with("dev-dependencies")
            && !ANYHOW_ALLOWED.contains(&name)
        {
            findings.push(format!(
                "[{table}] library crate `{name}` must return typed `thiserror` errors, not `anyhow`"
            ));
        }
        if name == "adamantine-core" && CORE_FORBIDDEN_DEPS.contains(&dep) {
            findings.push(format!(
                "[{table}] the pure domain crate must not depend on infrastructure crate `{dep}`"
            ));
        }
    }
    findings
}

/// Every `(table, dependency name, spec)` across the normal, dev and build tables, including
/// `[target.'cfg(..)'.*]` ones.
fn dependencies(manifest: &Table) -> Vec<(String, &str, &Value)> {
    const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut scopes: Vec<(String, &Table)> = vec![(String::new(), manifest)];
    if let Some(targets) = manifest.get("target").and_then(Value::as_table) {
        for (cfg, target) in targets {
            if let Some(target) = target.as_table() {
                scopes.push((format!("target.{cfg}."), target));
            }
        }
    }
    let mut out = Vec::new();
    for (prefix, scope) in scopes {
        for table in TABLES {
            if let Some(deps) = scope.get(table).and_then(Value::as_table) {
                for (dep, spec) in deps {
                    out.push((format!("{prefix}{table}"), dep.as_str(), spec));
                }
            }
        }
    }
    out
}

/// Whether `line` declares a `static` (`thread_local!` contents included) whose type holds
/// state, by [`STATE_TYPES`].
fn declares_stateful_static(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let declares = match words.next() {
        Some("static") => true,
        Some(visibility) if visibility.starts_with("pub") => words.next() == Some("static"),
        _ => false,
    };
    declares && STATE_TYPES.iter().any(|state| line.contains(state))
}

/// Findings for one source file under a crate's `src/`, given its workspace-relative path.
fn source_findings(rel_path: &str, text: &str) -> Vec<String> {
    let mut findings = Vec::new();
    let compact: String = text.split_whitespace().collect();
    if compact.contains("expect(unsafe_code") && !rel_path.starts_with(UNSAFE_ALLOWED_DIR) {
        findings.push(format!(
            "`#[expect(unsafe_code)]` is only sanctioned under {UNSAFE_ALLOWED_DIR}; unsafe code \
             elsewhere is a maintainer decision"
        ));
    }
    if rel_path.starts_with("crates/core/src/") {
        for token in CORE_FORBIDDEN_TOKENS {
            if text.contains(token) {
                findings.push(format!(
                    "the pure domain crate must hold no process-global state and read no \
                     environment, found `{token}`; move it to config or diagnostics"
                ));
            }
        }
    }
    if !rel_path.starts_with("crates/core/src/")
        && !SANCTIONED_GLOBALS.iter().any(|(path, _)| *path == rel_path)
        && text.lines().any(declares_stateful_static)
    {
        findings.push(
            "a `static` holding state is a process global, sanctioned only where the state is \
             process-wide; keep it in an owner passed explicitly, or add the file to \
             SANCTIONED_GLOBALS with that reason"
                .to_owned(),
        );
    }
    let module_name = Path::new(rel_path)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| *stem != "mod")
        .or_else(|| {
            Path::new(rel_path)
                .parent()
                .and_then(Path::file_name)
                .and_then(|dir| dir.to_str())
        });
    if let Some(module) = module_name.filter(|module| VAGUE_MODULE_NAMES.contains(module)) {
        findings.push(format!(
            "module `{module}` names no concept; name it after what it owns"
        ));
    }
    findings
}

/// Findings for a crate's top-level `tests/*.rs` file names.
fn test_layout_findings(crate_rel: &str, top_level_tests: &[String]) -> Vec<String> {
    let Some(allowed) = ALLOWED_TOP_LEVEL_TESTS
        .iter()
        .find(|(dir, _)| *dir == crate_rel)
        .map(|(_, allowed)| *allowed)
    else {
        return Vec::new();
    };
    top_level_tests
        .iter()
        .filter(|file| !allowed.contains(&file.as_str()))
        .map(|file| {
            format!(
                "{crate_rel}/tests/{file}: a new test binary here is expensive to link; add the \
                 tests as a module of the crate's existing integration binary"
            )
        })
        .collect()
}

fn member_dirs(root: &Path) -> Result<Vec<PathBuf>, String> {
    let manifest = read_manifest(&root.join("Cargo.toml"))?;
    let members = manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(Value::as_array)
        .ok_or("root Cargo.toml has no [workspace] members array")?;
    members
        .iter()
        .map(|member| {
            member
                .as_str()
                .map(|member| root.join(member))
                .ok_or_else(|| format!("workspace member is not a string: {member}"))
        })
        .collect()
}

fn read_manifest(path: &Path) -> Result<Table, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    text.parse::<Table>()
        .map_err(|err| format!("failed to parse {}: {err}", path.display()))
}

fn rust_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries =
            fs::read_dir(&dir).map_err(|err| format!("failed to list {}: {err}", dir.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|err| format!("failed to list {}: {err}", dir.display()))?
                .path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    Ok(files)
}

fn top_level_test_files(tests_dir: &Path) -> Result<Vec<String>, String> {
    if !tests_dir.is_dir() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(tests_dir)
        .map_err(|err| format!("failed to list {}: {err}", tests_dir.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|err| format!("failed to list {}: {err}", tests_dir.display()))?
            .path();
        if path.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            files.extend(path.file_name().and_then(|n| n.to_str()).map(str::to_owned));
        }
    }
    Ok(files)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::{lint, manifest_findings, source_findings, test_layout_findings};

    fn manifest(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn the_workspace_follows_its_own_rules() {
        lint(&crate::workspace_root()).unwrap();
    }

    #[test]
    fn an_outward_dependency_from_core_is_refused() {
        let findings = manifest_findings(&manifest(
            "[package]\nname = \"adamantine-core\"\n[lints]\nworkspace = true\n\
             [dependencies]\nadamantine-app.workspace = true\ntokio.workspace = true\n",
        ));
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert!(findings[0].contains("must not depend on `adamantine-app`"));
        assert!(findings[1].contains("infrastructure crate `tokio`"));
    }

    #[test]
    fn anyhow_is_refused_outside_the_binaries_except_in_tests() {
        let library = "[package]\nname = \"adamantine-storage\"\n[lints]\nworkspace = true\n";
        let runtime = format!("{library}[dependencies]\nanyhow.workspace = true\n");
        let dev = format!("{library}[dev-dependencies]\nanyhow.workspace = true\n");
        assert_eq!(manifest_findings(&manifest(&runtime)).len(), 1);
        assert!(manifest_findings(&manifest(&dev)).is_empty());
    }

    #[test]
    fn a_target_specific_dependency_is_checked_too() {
        let findings = manifest_findings(&manifest(
            "[package]\nname = \"adamantine-app\"\n[lints]\nworkspace = true\n\
             [target.'cfg(unix)'.dependencies]\nadamantine-diagnostics.workspace = true\n",
        ));
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].contains("target.cfg(unix).dependencies"));
    }

    #[test]
    fn a_crate_may_name_itself_as_a_dev_dependency_for_its_features() {
        let findings = manifest_findings(&manifest(
            "[package]\nname = \"adamantine-backup\"\n[lints]\nworkspace = true\n\
             [dev-dependencies]\nadamantine-backup = { workspace = true, features = [\"test-support\"] }\n",
        ));
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn an_inline_version_unprefixed_unlisted_name_and_missing_lints_are_refused() {
        let findings = manifest_findings(&manifest(
            "[package]\nname = \"widgets\"\n[dependencies]\nserde = \"1\"\n",
        ));
        assert_eq!(findings.len(), 4, "{findings:?}");
    }

    #[test]
    fn unsafe_code_is_sanctioned_only_in_the_os_reauth_shells() {
        let attribute = "#[expect(\n    unsafe_code,\n    reason = \"x\"\n)]\nmod shell;";
        assert!(source_findings("crates/app/src/os_reauth/mod.rs", attribute).is_empty());
        assert_eq!(
            source_findings("crates/gui/src/window.rs", attribute).len(),
            1
        );
    }

    #[test]
    fn core_refuses_process_globals_and_environment_reads() {
        let text =
            "static CACHE: OnceLock<u8> = OnceLock::new();\nfn f() { std::env::var(\"X\"); }";
        assert_eq!(source_findings("crates/core/src/session.rs", text).len(), 2);
        assert!(source_findings("crates/config/src/lib.rs", text).is_empty());
    }

    #[test]
    fn a_stateful_static_is_refused_outside_the_sanctioned_globals() {
        for stateful in [
            "static SLOT: Mutex<Vec<u8>> = Mutex::new(Vec::new());",
            "pub(crate) static DONE: OnceLock<()> = OnceLock::new();",
            "thread_local! {\n    static COUNT: Cell<usize> = const { Cell::new(0) };\n}",
            "static mut COUNT: AtomicUsize = AtomicUsize::new(0);",
        ] {
            assert_eq!(
                source_findings("crates/gui/src/window.rs", stateful).len(),
                1,
                "{stateful}"
            );
            assert!(source_findings("crates/config/src/lib.rs", stateful).is_empty());
        }
    }

    #[test]
    fn a_static_of_constant_data_is_not_a_process_global() {
        for constant in [
            "static TABLE: LazyLock<SyntaxSet> = LazyLock::new(load);",
            "static WORK: WorkSlot<Request> = WorkSlot { busy: \"busy\" };",
            "/// A `static` behind a Mutex would be refused.",
        ] {
            assert!(
                source_findings("crates/gui/src/window.rs", constant).is_empty(),
                "{constant}"
            );
        }
    }

    #[test]
    fn vague_module_names_are_refused_as_files_and_directories() {
        assert_eq!(source_findings("crates/app/src/utils.rs", "").len(), 1);
        assert_eq!(
            source_findings("crates/app/src/helpers/mod.rs", "").len(),
            1
        );
        assert!(source_findings("crates/app/src/chat/mod.rs", "").is_empty());
    }

    #[test]
    fn a_new_top_level_test_binary_is_refused_where_tests_share_one() {
        let files = ["signal_quit.rs".to_owned(), "new_area.rs".to_owned()];
        let findings = test_layout_findings("crates/gui", &files);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].contains("new_area.rs"));
        assert!(test_layout_findings("crates/app", &files).is_empty());
    }
}
