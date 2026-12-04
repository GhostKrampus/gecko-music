//! Your package's settings, as the host passes them.
//!
//! Settings are declared in gko.json (`"settings": [...]`, see docs/sdk.md)
//! and the app draws the settings page from that. Every call's input has a
//! `settings` object holding the current values. Fields declared with
//! `"secret": true` (passwords, tokens) are kept in the phone's keystore and
//! merged in for each call only; never write them to files or logs.
//!
//! Values a package wants to keep (an OAuth refresh token it got, say) go
//! back to the host in a call's answer under `"store"`: `{"store":
//! {"refresh_token": "…"}}`. Fields the manifest marks secret are saved in
//! the keystore, the rest with the settings.

use serde_json::Value;

use crate::{CallError, CallResult};

/// A view of `input.settings` (or of `input` itself when it has none).
#[derive(Debug, Clone, Copy)]
pub struct Settings<'a>(pub &'a Value);

impl<'a> Settings<'a> {
    #[must_use]
    pub fn of(input: &'a Value) -> Settings<'a> {
        Settings(
            input
                .get("settings")
                .filter(|s| s.is_object())
                .unwrap_or(input),
        )
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.0.get(key).filter(|v| !v.is_null())
    }

    /// A non-empty string.
    pub fn str(&self, key: &str) -> Option<&'a str> {
        self.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// A string the package can't work without; `label` is what the person
    /// sees ("Enter your `label`").
    ///
    /// # Errors
    /// [`CallError::bad_input`] naming `label` if the setting is empty.
    pub fn require(&self, key: &str, label: &str) -> CallResult<&'a str> {
        self.str(key).ok_or_else(|| {
            CallError::bad_input(format!("Enter your {label} in the package's settings"))
        })
    }

    /// A secret (password, token). Missing secrets mean the person has to
    /// log in.
    ///
    /// # Errors
    /// An auth-required error if the secret isn't set.
    pub fn secret(&self, key: &str) -> CallResult<&'a str> {
        self.str(key)
            .ok_or_else(|| CallError::auth_required("Log in to continue"))
    }

    #[must_use]
    pub fn bool(&self, key: &str, default: bool) -> bool {
        match self.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "yes" | "on"),
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
            _ => default,
        }
    }

    #[must_use]
    pub fn num(&self, key: &str, default: f64) -> f64 {
        match self.get(key) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
            Some(Value::String(s)) => s.parse().unwrap_or(default),
            _ => default,
        }
    }

    /// A URL setting: trimmed, without a trailing slash, `https://` added
    /// when the person left the scheme out.
    ///
    /// # Errors
    /// [`CallError::bad_input`] if the setting is empty or not an http(s) URL.
    pub fn url(&self, key: &str, label: &str) -> CallResult<String> {
        let mut u = self.require(key, label)?.trim_end_matches('/').to_string();
        if !u.contains("://") {
            u = format!("https://{u}");
        }
        let lower = u.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err(CallError::bad_input(format!(
                "Enter an http:// or https:// address for your {label}"
            )));
        }
        Ok(u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_values() {
        let input =
            json!({"settings": {"server": " music.example.com/ ", "on": "yes", "n": 3, "pw": ""}});
        let s = Settings::of(&input);
        assert_eq!(
            s.url("server", "server address").unwrap(),
            "https://music.example.com"
        );
        let other = json!({"settings": {"a": "file:///etc/passwd", "b": "HTTP://x"}});
        let o = Settings::of(&other);
        assert!(o.url("a", "server").is_err());
        assert_eq!(o.url("b", "server").unwrap(), "HTTP://x");
        assert!(s.bool("on", false));
        assert!(s.bool("missing", true));
        assert!((s.num("n", 0.0) - 3.0).abs() < f64::EPSILON);
        assert_eq!(
            s.secret("pw").unwrap_err().code,
            gko_abi::status::AUTH_REQUIRED
        );
        assert!(s
            .require("nope", "user name")
            .unwrap_err()
            .message
            .contains("user name"));
        // Without a settings object the input itself is used.
        assert_eq!(Settings::of(&json!({"a": "b"})).str("a"), Some("b"));
    }
}
