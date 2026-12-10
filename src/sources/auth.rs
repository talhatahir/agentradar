//! How the agent CLI is signed in, read from `claude auth status --json`.
//!
//! Only `authMethod` is documented. `loggedIn`, `apiProvider` and
//! `subscriptionType` are read when present, so a version without them
//! shows less, never something wrong. The email address and organisation
//! the command also prints are never read.
//!
//! Nothing here is needed: any failure (no CLI, a timeout, output that is
//! not JSON) means there is simply nothing to show.

use std::time::Duration;

use serde_json::Value;

use super::agents::BINARY_ENV;
use super::subprocess;
use crate::model::Login;

/// How long `claude auth status` may take.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// Run `claude auth status --json` and read it. The command exits with 1
/// when signed out but still prints its JSON, so the exit code is not
/// looked at.
pub fn read(timeout: Duration) -> Option<Login> {
    let binary = std::env::var(BINARY_ENV).unwrap_or_else(|_| "claude".to_string());
    let finished = subprocess::run(binary.as_ref(), &["auth", "status", "--json"], timeout).ok()?;
    parse(&finished.stdout)
}

/// Read the JSON `claude auth status --json` prints. `None` when it is not
/// a JSON object or says nothing about how the CLI is signed in.
pub fn parse(text: &str) -> Option<Login> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let word = |key: &str| object.get(key).and_then(Value::as_str).and_then(clean);
    let login = Login {
        method: word("authMethod"),
        logged_in: object.get("loggedIn").and_then(Value::as_bool),
        provider: word("apiProvider"),
        subscription: word("subscriptionType"),
    };
    (login.method.is_some() || login.logged_in.is_some()).then_some(login)
}

/// A short word as given, or `None` for one that is empty, long or holds
/// anything but letters, digits, `_`, `-`, `.` and spaces: such a value
/// goes on screen, so nothing odd is let through.
fn clean(text: &str) -> Option<String> {
    let text = text.trim();
    let fine = !text.is_empty()
        && text.chars().count() <= 32
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '));
    fine.then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_method_and_plan_and_nothing_personal() {
        let login = parse(
            r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty",
                "subscriptionType": "max", "email": "dev@example.com",
                "orgName": "Demo Org", "orgId": "demo-1"}"#,
        )
        .unwrap();
        assert_eq!(
            login,
            Login {
                method: Some("claude.ai".to_string()),
                logged_in: Some(true),
                provider: Some("firstParty".to_string()),
                subscription: Some("max".to_string()),
            }
        );
        let json = serde_json::to_string(&login).unwrap();
        assert!(
            !json.contains("example.com") && !json.contains("Demo Org"),
            "{json}"
        );
    }

    #[test]
    fn anything_unreadable_is_nothing() {
        for text in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"email": "dev@example.com"}"#,
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
        // Odd values are left out, the rest kept.
        let login =
            parse(r#"{"authMethod": "api_key", "subscriptionType": "a\u001b[31m"}"#).unwrap();
        assert_eq!(login.method.as_deref(), Some("api_key"));
        assert_eq!(login.subscription, None);
        let login = parse(r#"{"authMethod": 7, "loggedIn": false}"#).unwrap();
        assert_eq!((login.method, login.logged_in), (None, Some(false)));
    }

    #[test]
    fn a_missing_cli_is_nothing() {
        // Run something that cannot exist instead of the agent CLI.
        let finished = subprocess::run(
            "/nonexistent/demo/claude".as_ref(),
            &["auth", "status", "--json"],
            TIMEOUT,
        );
        assert!(finished.is_err());
    }
}
