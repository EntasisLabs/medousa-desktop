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
#[serde(deny_unknown_fields)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleDirection {
    Upload,
    Download,
    #[default]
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
        #[serde(default)]
        rules: Vec<Rule>,
        #[serde(default)]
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
        if !target.supports_policy_updates() {
            return Err(
                "Atomic file transfer policy updates unavailable. Update the daemon.".into(),
            );
        }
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

// Send the revision captured with the reviewed policy, never a freshly fetched
// revision. A stale edit must be reconstructed and confirmed by the operator.
#[derive(Serialize)]
struct PolicyUpdate<'a> {
    expected_revision: &'a str,
    #[serde(flatten)]
    policy: &'a Policy,
}

pub async fn apply(client: &MedousaClient, change: Change) -> Result<(), String> {
    if !change.target.supports_policy_updates() {
        return Err("Atomic file transfer policy updates unavailable. Update the daemon.".into());
    }
    let update = PolicyUpdate {
        expected_revision: change.target.policy_revision.as_deref().unwrap(),
        policy: &change.policy,
    };
    let response: serde_json::Value = client
        .http()
        .post(
            &format!(
                "/v1/ssh/targets/{}/transfer-policy",
                urlencoding::encode(&change.target.id)
            ),
            &update,
        )
        .await
        .map_err(|e| {
            if matches!(&e, medousa_sdk::SdkError::Http(message) if message.starts_with("409 ")) {
                "Permissions changed elsewhere. Review the refreshed permissions and confirm your edit again.".into()
            } else {
                super::ssh::reason(e)
            }
        })?;
    if response["ok"] != true {
        return Err(
            "Daemon did not confirm the permission update; refresh before retrying.".into(),
        );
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
            policy_revision: Some("revision-opaque".into()),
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
    #[test]
    fn migrated_listing_preserves_legacy_grants_on_rule_edits() {
        let grant = json!({"direction":"download","local_path":"/tmp/a","remote_path":"/data/b","size_bytes":3,"sha256":"a".repeat(64)});
        let rule = json!({"local":{"kind":"directory","path":"/tmp/project"},"remote":{"kind":"exact","path":"/data/b"},"direction":"upload"});
        let mut listing = json!({"target_id":"fixture","name":"Fixture","host":"fixture.invalid","port":22,"username":"fixture","agent_access":false,"transfer_grants":[],"transfer_policy_revision":"opaque:27","transfer_policy":{"mode":"restricted","rules":[],"legacy_grants":[grant.clone()]}});
        let target = Target::parse(&listing).unwrap();
        let change = Change::add(target, serde_json::from_value(rule.clone()).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(PolicyUpdate {
                expected_revision: change.target.policy_revision.as_deref().unwrap(),
                policy: &change.policy
            })
            .unwrap(),
            json!({"mode":"restricted","expected_revision":"opaque:27","rules":[rule],"legacy_grants":[grant]})
        );
        for revision in [json!(null), json!(1), json!("")] {
            listing["transfer_policy_revision"] = revision;
            let old = Target::parse(&listing).unwrap();
            assert!(!old.supports_policy_updates());
            assert!(Change::mode(old.clone(), Mode::Full).is_err());
            assert!(Change::mode(old, Mode::Off).is_err());
        }
    }

    #[tokio::test]
    async fn mock_contract_posts_captured_revision_once_and_handles_conflict() {
        use axum::{Json, Router, http::StatusCode, response::IntoResponse, routing::post};
        use std::sync::{Arc, Mutex};
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = requests.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = MedousaClient::new(format!("http://{}", listener.local_addr().unwrap()));
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/v1/ssh/targets/fixture/transfer-policy",
                    post(move |Json(body): Json<serde_json::Value>| {
                        let observed = observed.clone();
                        async move {
                            observed.lock().unwrap().push(body.clone());
                            match body["expected_revision"].as_str() {
                                Some("stale") => {
                                    (StatusCode::CONFLICT, "stale transfer policy").into_response()
                                }
                                Some("active") => (
                                    StatusCode::BAD_REQUEST,
                                    "wait for active transfers before modifying policy",
                                )
                                    .into_response(),
                                Some("invalid") => {
                                    (StatusCode::UNPROCESSABLE_ENTITY, "invalid revision")
                                        .into_response()
                                }
                                Some("unconfirmed") => Json(json!({"ok":false})).into_response(),
                                _ => Json(json!({"ok":true})).into_response(),
                            }
                        }
                    }),
                ),
            )
            .await
            .unwrap()
        });
        for (revision, mode, expected) in [
            ("revision-opaque", Mode::Full, None),
            ("stale", Mode::Off, Some("confirm your edit again")),
            ("active", Mode::Restricted, Some("active transfers")),
            ("invalid", Mode::Off, Some("revision")),
            ("unconfirmed", Mode::Off, Some("did not confirm")),
        ] {
            let mut target = target(Some(Policy::Off));
            target.policy_revision = Some(revision.into());
            let change = Change::mode(target, mode).unwrap();
            let result = apply(&client, change).await;
            if let Some(expected) = expected {
                assert!(result.unwrap_err().contains(expected));
            } else {
                result.unwrap();
            }
        }
        let mut old = target(Some(Policy::Full));
        old.policy_revision = None;
        assert!(
            apply(
                &client,
                Change {
                    target: old,
                    policy: Policy::Off
                }
            )
            .await
            .is_err()
        );
        assert_eq!(
            *requests.lock().unwrap(),
            vec![
                json!({"mode":"full","expected_revision":"revision-opaque"}),
                json!({"mode":"off","expected_revision":"stale"}),
                json!({"mode":"restricted","expected_revision":"active","rules":[],"legacy_grants":[]}),
                json!({"mode":"off","expected_revision":"invalid"}),
                json!({"mode":"off","expected_revision":"unconfirmed"})
            ]
        );
        server.abort();
    }
}
