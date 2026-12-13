//! Authentication configuration: [`AuthKind`] and [`Auth`].

use std::fmt;

use serde::{Deserialize, Serialize};

/// Discriminator for `Auth`, used for labels and UI state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthKind {
    None,
    Basic,
    Bearer,
    Header,
    Query,
}

impl fmt::Display for AuthKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            AuthKind::None => "None",
            AuthKind::Basic => "Basic",
            AuthKind::Bearer => "Bearer",
            AuthKind::Header => "Header",
            AuthKind::Query => "Query",
        };
        f.write_str(s)
    }
}

/// Outbound-request authentication configuration. Its `Debug` text leaves out the password, the
/// token and the secret value.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[derive(Default)]
pub enum Auth {
    #[default]
    None,
    Basic {
        username: String,
        password: String,
    },
    Bearer {
        token: String,
    },
    Header {
        name: String,
        value: String,
    },
    Query {
        name: String,
        value: String,
    },
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = self.kind().to_string();
        let mut shown = f.debug_struct(&kind);
        match self {
            Auth::None => return shown.finish(),
            Auth::Bearer { .. } => {}
            Auth::Basic { username, .. } => {
                shown.field("username", username);
            }
            Auth::Header { name, .. } | Auth::Query { name, .. } => {
                shown.field("name", name);
            }
        }
        shown.finish_non_exhaustive()
    }
}

impl Auth {
    pub fn kind(&self) -> AuthKind {
        match self {
            Auth::None => AuthKind::None,
            Auth::Basic { .. } => AuthKind::Basic,
            Auth::Bearer { .. } => AuthKind::Bearer,
            Auth::Header { .. } => AuthKind::Header,
            Auth::Query { .. } => AuthKind::Query,
        }
    }

    /// This authentication in the mode `kind`: unchanged when it is in that mode already, and
    /// otherwise with every field of the new mode empty.
    pub fn in_mode(self, kind: AuthKind) -> Self {
        if self.kind() == kind {
            return self;
        }
        match kind {
            AuthKind::None => Self::None,
            AuthKind::Basic => Self::Basic {
                username: String::new(),
                password: String::new(),
            },
            AuthKind::Bearer => Self::Bearer {
                token: String::new(),
            },
            AuthKind::Header => Self::Header {
                name: String::new(),
                value: String::new(),
            },
            AuthKind::Query => Self::Query {
                name: String::new(),
                value: String::new(),
            },
        }
    }

    /// Whether it holds a non-empty password, token or secret value.
    pub fn holds_secret(&self) -> bool {
        match self {
            Self::None => false,
            Self::Basic {
                password: secret, ..
            }
            | Self::Bearer { token: secret }
            | Self::Header { value: secret, .. }
            | Self::Query { value: secret, .. } => !secret.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn auth_parses_and_round_trips_every_variant_through_toml() {
        let cases = [
            ("type = \"none\"", Auth::None),
            (
                "type = \"basic\"\nusername = \"user\"\npassword = \"pw\"",
                Auth::Basic {
                    username: "user".into(),
                    password: "pw".into(),
                },
            ),
            (
                "type = \"bearer\"\ntoken = \"sk-xyz\"",
                Auth::Bearer {
                    token: "sk-xyz".into(),
                },
            ),
            (
                "type = \"header\"\nname = \"X-Api-Key\"\nvalue = \"abc\"",
                Auth::Header {
                    name: "X-Api-Key".into(),
                    value: "abc".into(),
                },
            ),
            (
                "type = \"query\"\nname = \"api_key\"\nvalue = \"abc\"",
                Auth::Query {
                    name: "api_key".into(),
                    value: "abc".into(),
                },
            ),
        ];
        for (auth_section, expected) in cases {
            let parsed: Config = toml::from_str(&format!("[auth]\n{auth_section}\n")).unwrap();
            assert_eq!(parsed.auth, expected, "parsing [auth] {auth_section}");

            let saved = toml::to_string_pretty(&parsed).unwrap();
            let reloaded: Config = toml::from_str(&saved).unwrap();
            assert_eq!(reloaded.auth, expected, "reloading saved config:\n{saved}");
        }
    }

    #[test]
    fn the_debug_text_of_a_login_hides_its_secret() {
        let secret = || "hunter2".to_owned();
        for auth in [
            Auth::Basic {
                username: "ann".into(),
                password: secret(),
            },
            Auth::Bearer { token: secret() },
            Auth::Header {
                name: "X-Api-Key".into(),
                value: secret(),
            },
            Auth::Query {
                name: "api_key".into(),
                value: secret(),
            },
        ] {
            let shown = format!("{auth:?}");
            assert!(shown.contains(&auth.kind().to_string()), "{shown}");
            assert!(!shown.contains("hunter2"), "{shown}");
        }
    }

    #[test]
    fn auth_defaults_when_missing_from_toml() {
        let toml_str = r#"
            api_url = "http://localhost:5001/v1"
        "#;
        let cfg: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(cfg.auth, Auth::None);
    }

    #[test]
    fn auth_kind_display() {
        assert_eq!(AuthKind::None.to_string(), "None");
        assert_eq!(AuthKind::Basic.to_string(), "Basic");
        assert_eq!(AuthKind::Bearer.to_string(), "Bearer");
        assert_eq!(AuthKind::Header.to_string(), "Header");
        assert_eq!(AuthKind::Query.to_string(), "Query");
    }

    #[test]
    fn only_a_filled_in_secret_counts_as_held() {
        for (auth, held) in [
            (Auth::None, false),
            (Auth::Bearer { token: "t".into() }, true),
            (
                Auth::Bearer {
                    token: String::new(),
                },
                false,
            ),
            (
                Auth::Basic {
                    username: String::new(),
                    password: "p".into(),
                },
                true,
            ),
            (
                Auth::Basic {
                    username: "ann".into(),
                    password: String::new(),
                },
                false,
            ),
        ] {
            assert_eq!(auth.holds_secret(), held, "{auth:?}");
        }
    }
}
