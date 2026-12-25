use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=ADAMANTINE_CHANNEL");
    let Ok(channel) = std::env::var("ADAMANTINE_CHANNEL") else {
        // A developer build names no commit. Watching the commit would rebuild this crate and
        // every crate and test binary above it after each `git commit`.
        stamp("unknown", "unknown", "", "-dev");
        return;
    };

    let hash =
        git_output(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    let dirty = match Command::new("git")
        .args(["diff-index", "--quiet", "HEAD", "--"])
        .status()
    {
        Ok(status) if status.success() => "",
        Ok(_) => "+dirty",
        Err(_) => "",
    };
    let separator = if channel == "stable" { '+' } else { '-' };
    stamp(&channel, &hash, dirty, &format!("{separator}{hash}{dirty}"));
    for path in git_state_files() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

/// Hands the values that `build_info` reads to rustc.
fn stamp(channel: &str, commit: &str, dirty: &str, descriptor: &str) {
    println!("cargo:rustc-env=ADAMANTINE_CHANNEL={channel}");
    println!("cargo:rustc-env=ADAMANTINE_COMMIT={commit}");
    println!("cargo:rustc-env=ADAMANTINE_GIT_DIRTY={dirty}");
    println!("cargo:rustc-env=ADAMANTINE_VERSION_DESCRIPTOR={descriptor}");
}

/// The files whose change moves the commit reported above: `HEAD` and the ref it points to (or
/// `packed-refs` when that ref is packed). Resolved through git so worktrees, where `.git` is a
/// file, work. Only existing files are returned because cargo reruns a build script on every
/// build when a watched path is missing.
///
/// The index is deliberately not watched: `git status` and editors' git integrations rewrite it
/// constantly, and each rewrite rebuilt this crate and every test binary above it. The dirty flag
/// is therefore sampled when the commit moves (and on every clean build, which is how releases
/// are built), not on every working-tree edit.
fn git_state_files() -> Vec<PathBuf> {
    let current_ref = git_output(&["symbolic-ref", "--quiet", "HEAD"]);
    ["HEAD", "packed-refs"]
        .into_iter()
        .map(str::to_owned)
        .chain(current_ref)
        .filter_map(|name| git_path(&name))
        .filter(|path| path.exists())
        .collect()
}

fn git_path(name: &str) -> Option<PathBuf> {
    let printed = git_output(&["rev-parse", "--git-path", name])?;
    let cwd = std::env::current_dir().ok()?;
    Some(cwd.join(printed))
}

fn git_output(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
}
