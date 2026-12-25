//! Which links of a rendered message may be opened.
//!
//! Messages come from a model or from imported chats, so a link in one is untrusted. The
//! component would hand any scheme to the operating system's opener, which for `file:`,
//! `smb:` or an application's own scheme can start something the user never meant to open.
//! Only web and mail links are opened, and only on a click or a key press.

use gpui::{App, ClickEvent, MouseButton, SharedString, Window};

const OPENABLE_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

/// The scheme of `url` (RFC 3986: a letter, then letters, digits, `+`, `-` or `.`, before the
/// first colon), or `None` when it does not start with one. Nothing is trimmed, so a URL hidden
/// behind whitespace or control characters has no scheme.
pub fn scheme_of(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some(scheme)
}

/// Whether a click or a key press on `url` may open it: its scheme is http, https or mailto, in
/// any case.
pub fn is_openable(url: &str) -> bool {
    scheme_of(url).is_some_and(|scheme| {
        OPENABLE_SCHEMES
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(scheme))
    })
}

/// The click handler of every rendered message: opens `url` with the platform opener when it
/// is [openable](is_openable), and otherwise logs the refusal, naming the scheme only because
/// the rest of the URL may hold something private.
///
/// Takes the clicks the component's own handler takes: the primary and middle buttons, a key
/// press, and a touch that is not a long press.
pub fn open_link(url: &SharedString, event: &ClickEvent, _window: &mut Window, cx: &mut App) {
    let opens = match event {
        ClickEvent::Mouse(click) => {
            matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
        }
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    };
    if !opens {
        return;
    }
    if is_openable(url) {
        cx.open_url(url);
    } else {
        tracing::warn!(scheme = scheme_of(url).unwrap_or(""), "links.refused");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_and_mail_links_may_be_opened_whatever_the_case_of_the_scheme() {
        for url in [
            "https://example.com/a?b=c#d",
            "http://example.com",
            "HTTPS://EXAMPLE.COM",
            "Http://example.com",
            "mailto:someone@example.com",
            "MAILTO:someone@example.com",
        ] {
            assert!(is_openable(url), "{url}");
        }
    }

    #[test]
    fn every_other_scheme_is_refused() {
        for url in [
            "file:///etc/passwd",
            "FILE:///etc/passwd",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "smb://host/share",
            "ftp://example.com",
            "data:text/html;base64,AAAA",
            "vscode://open",
            "tel:+15555550100",
        ] {
            assert!(!is_openable(url), "{url}");
        }
    }

    #[test]
    fn a_destination_without_a_clean_scheme_is_refused() {
        for url in [
            "",
            "example.com/page",
            "//example.com",
            "/etc/passwd",
            "https",
            " https://example.com",
            "java\nscript:alert(1)",
            "ht tp://example.com",
            "\u{1}https://example.com",
            "1https://example.com",
        ] {
            assert!(!is_openable(url), "{url:?}");
        }
    }

    #[test]
    fn the_scheme_is_reported_for_the_log_without_the_rest_of_the_url() {
        assert_eq!(scheme_of("file:///etc/passwd?token=secret"), Some("file"));
        assert_eq!(scheme_of("no scheme here"), None);
    }
}
