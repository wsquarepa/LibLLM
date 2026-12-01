//! The process's panic hook, which keeps a markdown parser panic's message off stderr.
//!
//! markdown-rs panics on some input, and a slicing panic's message quotes the text being
//! parsed: a private message body. The crate's markdown parse and the toolkit contain those
//! panics, but the hook runs first and would print the message.

use std::panic::{self, Location, PanicHookInfo};
use std::path::Path;

/// The directory name prefix of the markdown crate's source in Cargo's registry, which a
/// version follows (`markdown-1.0.0`).
const MARKDOWN_SOURCE_PREFIX: &str = "markdown-";

type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Send + Sync + 'static>;

/// Replaces the process's panic hook. A panic located in the markdown crate's source prints its
/// thread and location without its message; every other panic prints what the hook it replaces
/// printed. Called once, by `main`, before anything parses markdown.
pub fn install() {
    let default = panic::take_hook();
    panic::set_hook(redacting(
        is_markdown_source,
        |report| eprintln!("{report}"),
        default,
    ));
}

/// Whether `file`, a panic location's path, is in the markdown crate's source. Ceiling: only the
/// registry's `markdown-<version>` directory is recognised, so a vendored or git checkout of the
/// crate under another directory name prints its panics in full.
fn is_markdown_source(file: &str) -> bool {
    Path::new(file).components().any(|component| {
        component.as_os_str().to_str().is_some_and(|name| {
            name.strip_prefix(MARKDOWN_SOURCE_PREFIX)
                .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
        })
    })
}

/// A hook that hands `print` the redacted report of a panic whose location `redacts`, and passes
/// every other panic to `otherwise`.
fn redacting(
    redacts: impl Fn(&str) -> bool + Send + Sync + 'static,
    print: impl Fn(String) + Send + Sync + 'static,
    otherwise: Hook,
) -> Hook {
    Box::new(move |info| match info.location() {
        Some(location) if redacts(location.file()) => print(redacted_report(location)),
        _ => otherwise(info),
    })
}

fn redacted_report(location: &Location<'_>) -> String {
    let current = std::thread::current();
    let thread = current.name().unwrap_or("<unnamed>");
    format!(
        "thread '{thread}' panicked at {location}: the markdown parser's message is withheld \
         because it can quote a private message"
    )
}

#[cfg(test)]
mod tests {
    use std::panic::catch_unwind;
    use std::sync::{Arc, Mutex};

    use super::*;

    const SECRET: &str = "the private message body";

    #[test]
    fn a_registry_markdown_source_path_is_recognised_and_other_crates_are_not() {
        assert!(is_markdown_source(
            "/home/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/markdown-1.0.0/src/util/slice.rs"
        ));
        assert!(is_markdown_source("markdown-1.0.0/src/tokenizer.rs"));
        assert!(!is_markdown_source("crates/gui/src/markdown.rs"));
        assert!(!is_markdown_source(
            "/home/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/markdown-it-0.6.0/src/lib.rs"
        ));
    }

    // One test owns the process-wide hook, so that no other test's panic passes through it.
    #[test]
    fn a_redacted_panic_prints_its_location_but_not_its_message_and_others_pass_through() {
        let printed = Arc::new(Mutex::new(Vec::<String>::new()));
        let passed = Arc::new(Mutex::new(0_usize));
        let this_file = file!();
        let previous = panic::take_hook();
        panic::set_hook(redacting(
            move |file| file == this_file,
            {
                let printed = Arc::clone(&printed);
                move |report| printed.lock().unwrap().push(report)
            },
            {
                let passed = Arc::clone(&passed);
                Box::new(move |_| *passed.lock().unwrap() += 1)
            },
        ));
        let redacted_line = line!() + 1;
        let stand_in = catch_unwind(|| panic!("byte index 3 is inside {SECRET}"));
        panic::set_hook(redacting(
            |_| false,
            |_| unreachable!("nothing is redacted"),
            {
                let passed = Arc::clone(&passed);
                Box::new(move |_| *passed.lock().unwrap() += 1)
            },
        ));
        let passed_through = catch_unwind(|| panic!("{SECRET}"));
        panic::set_hook(previous);

        assert!(stand_in.is_err() && passed_through.is_err());
        let printed = printed.lock().unwrap();
        assert_eq!(printed.len(), 1);
        assert!(
            printed[0].contains(&format!("{this_file}:{redacted_line}:")),
            "{}",
            printed[0]
        );
        assert!(!printed[0].contains(SECRET), "{}", printed[0]);
        assert_eq!(*passed.lock().unwrap(), 1);
    }
}
