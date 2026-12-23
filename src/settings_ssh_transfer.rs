//! Owner-scoped SSH transfer permissions. Legacy exact grants are displayed
//! separately; they must never be converted into broader path permissions.
use super::ssh::Target;
use medousa_sdk::MedousaClient;
use serde::{Deserialize, Serialize};

pub const FIELDS: [&str; 2] = ["transfer.local", "transfer.remote"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub direction: Direction,
    pub local_path: String,
    pub remote_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

// Mirrors StorePath::parse, not Path::components (which normalizes aliases).
pub fn validate_path(path: &str) -> Result<(), String> {
    let valid = path.strip_prefix('/').is_some_and(|p| {
        p.len() <= 1024
            && p.is_ascii()
            && p.split('/').count() <= 64
            && p.split('/').all(|s| {
                let base = s.split('.').next().unwrap_or("").to_ascii_uppercase();
                !s.is_empty()
                    && !matches!(s, "." | "..")
                    && !s.ends_with(['.', ' '])
                    && !s.contains(['\\', '<', '>', ':', '"', '|', '?', '*'])
                    && !s.chars().any(char::is_control)
                    && !matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                    && !base
                        .strip_prefix("COM")
                        .or_else(|| base.strip_prefix("LPT"))
                        .is_some_and(|x| x.len() == 1 && (b'1'..=b'9').contains(&x.as_bytes()[0]))
            })
    });
    if valid {
        Ok(())
    } else {
        Err(
            "Use an exact absolute POSIX file path (ASCII, no dot segments, aliases or wildcards)."
                .into(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Off,
    Full,
    Restricted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Exact,
    #[default]
    Directory,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRule {
    pub kind: PathKind,
    pub path: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleDirection {
    Upload,
    Download,
    Both,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub local: PathRule,
    pub remote: PathRule,
    pub direction: RuleDirection,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Policy {
    Off,
    Full,
    Restricted {
        rules: Vec<Rule>,
        legacy_grants: Vec<Grant>,
    },
}
impl Policy {
    pub fn new(mode: Mode) -> Self {
        match mode {
            Mode::Off => Self::Off,
            Mode::Full => Self::Full,
            Mode::Restricted => Self::Restricted {
                rules: vec![],
                legacy_grants: vec![],
            },
        }
    }
    pub fn mode(&self) -> Mode {
        match self {
            Self::Off => Mode::Off,
            Self::Full => Mode::Full,
            Self::Restricted { .. } => Mode::Restricted,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub target: Target,
    pub policy: Policy,
}
impl Change {
    pub fn mode(target: Target, mode: Mode) -> Result<Self, String> {
        let previous = target
            .policy
            .as_ref()
            .ok_or("File transfer policy unsupported. Update the daemon.")?;
        let policy = if mode == previous.mode() {
            previous.clone()
        } else {
            Policy::new(mode)
        };
        Ok(Self { target, policy })
    }
    pub fn add(target: Target, rule: Rule) -> Result<Self, String> {
        for path in [&rule.local, &rule.remote] {
            if path.kind != PathKind::Directory || path.path != "/" {
                validate_path(&path.path)?;
            }
        }
        let mut c = Self::mode(target, Mode::Restricted)?;
        if c.target.policy.as_ref().map(Policy::mode) != Some(Mode::Restricted) {
            return Err("Select Restricted access first.".into());
        }
        if let Policy::Restricted {
            rules,
            legacy_grants,
        } = &mut c.policy
        {
            if rules.contains(&rule) {
                return Err("Rule already exists.".into());
            }
            if rules.len() + legacy_grants.len() >= 64 {
                return Err("At most 64 rules and legacy grants.".into());
            }
            rules.push(rule);
        }
        Ok(c)
    }
    pub fn remove(target: Target, rule: &Rule) -> Result<Self, String> {
        let mut c = Self::mode(target, Mode::Restricted)?;
        if c.target.policy.as_ref().map(Policy::mode) != Some(Mode::Restricted) {
            return Err("Select Restricted access first.".into());
        }
        if let Policy::Restricted { rules, .. } = &mut c.policy {
            rules.retain(|r| r != rule);
        }
        Ok(c)
    }
    pub fn revoke(target: Target, grant: &Grant) -> Result<Self, String> {
        let mut c = Self::mode(target, Mode::Restricted)?;
        if c.target.policy.as_ref().map(Policy::mode) != Some(Mode::Restricted) {
            return Err("Select Restricted access first.".into());
        }
        if let Policy::Restricted { legacy_grants, .. } = &mut c.policy {
            legacy_grants.retain(|g| g != grant);
        }
        Ok(c)
    }
}

// The observed daemon contract accepts a whole policy, without CAS. Off
// is safe even against a concurrent edit: it cannot broaden access. Full
// and restricted replacement must wait for atomic compare-and-set support.
pub async fn apply(client: &MedousaClient, change: Change) -> Result<(), String> {
    if change.target.policy.is_none() || change.policy != Policy::Off {
        return Err(
            "Daemon does not support atomic file transfer policy updates; update required.".into(),
        );
    }
    let response: serde_json::Value = client
        .http()
        .post(
            &format!(
                "/v1/ssh/targets/{}/transfer-policy",
                urlencoding::encode(&change.target.id)
            ),
            &change.policy,
        )
        .await
        .map_err(super::ssh::reason)?;
    if response["ok"] != true {
        return Err("Daemon did not confirm revocation; refresh before retrying.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn target(policy: Option<Policy>) -> Target {
        Target {
            id: "fixture".into(),
            name: "Fixture".into(),
            host: "fixture.invalid".into(),
            port: 22,
            username: "fixture".into(),
            agents: false,
            grants: None,
            policy,
        }
    }
    #[test]
    fn restricted_legacy_and_empty_never_become_full() {
        let policy: Policy = serde_json::from_value(json!({"mode":"restricted","rules":[],"legacy_grants":[{"direction":"upload","local_path":"/a","remote_path":"/b","size_bytes":3,"sha256":"a".repeat(64)}]})).unwrap();
        let Policy::Restricted { legacy_grants, .. } = &policy else {
            panic!()
        };
        let change = Change::revoke(target(Some(policy.clone())), &legacy_grants[0]).unwrap();
        assert_eq!(change.policy, Policy::new(Mode::Restricted));
        assert_eq!(
            serde_json::to_value(change.policy).unwrap(),
            json!({"mode":"restricted","rules":[],"legacy_grants":[]})
        );
        assert!(Change::mode(target(None), Mode::Full).is_err());
    }
    #[tokio::test]
    async fn mock_contract_only_revokes_and_rejects_unconfirmed_response() {
        use axum::{Json, Router, routing::post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = MedousaClient::new(format!("http://{}", listener.local_addr().unwrap()));
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/v1/ssh/targets/fixture/transfer-policy",
                    post(|Json(body): Json<serde_json::Value>| async move {
                        assert_eq!(body, json!({"mode":"off"}));
                        Json(json!({"ok":false}))
                    }),
                ),
            )
            .await
            .unwrap()
        });
        assert!(
            apply(
                &client,
                Change::mode(target(Some(Policy::Off)), Mode::Full).unwrap()
            )
            .await
            .unwrap_err()
            .contains("atomic")
        );
        assert!(
            apply(
                &client,
                Change::mode(target(Some(Policy::Full)), Mode::Off).unwrap()
            )
            .await
            .unwrap_err()
            .contains("did not confirm")
        );
        server.abort();
    }
}
