//! A URL as an error, a log line or the user interface shows it.

use reqwest::Url;

const HIDDEN_URL: &str = "the configured URL";

/// `url` without its login, query and fragment, each of which can hold a secret. It reads "the
/// configured URL" when it is not a whole `http` or `https` URL, so that it is not known which
/// part of it is the login.
pub fn shown_url(url: &str) -> String {
    without_secrets(url).unwrap_or_else(|| HIDDEN_URL.to_owned())
}

fn without_secrets(url: &str) -> Option<String> {
    let mut url = Url::parse(url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))?;
    // A `/`, `?` or `#` typed into a password ends the host early, which leaves the rest of the
    // login, up to its `@`, behind the host.
    let behind_host = [Some(url.path()), url.query(), url.fragment()];
    if behind_host.iter().flatten().any(|part| part.contains('@')) {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_is_shown_without_what_can_hold_a_secret() {
        for (url, shown) in [
            ("http://h:5001/v1/models", "http://h:5001/v1/models"),
            ("http://ann:hunter2@h/v1", "http://h/v1"),
            ("http://ann:hun)'ter2@h/v1", "http://h/v1"),
            ("HTTPS://ann:hunter2@h/v1", "https://h/v1"),
            ("http://hunter2@h/v1", "http://h/v1"),
            ("http://h/v1?api_key=hunter2#hunter2", "http://h/v1"),
            ("ann:hunter2@h:1/v1", HIDDEN_URL),
            ("ftp://ann:hunter2@h/v1", HIDDEN_URL),
            ("http://ann:hunter2@/v1", HIDDEN_URL),
            ("http://ann:12/hunter2@h/v1", HIDDEN_URL),
            ("http://ann:12?hunter2@h/v1", HIDDEN_URL),
            ("http://ann:12#hunter2@h/v1", HIDDEN_URL),
            ("", HIDDEN_URL),
        ] {
            assert_eq!(shown_url(url), shown, "{url}");
        }
    }
}
