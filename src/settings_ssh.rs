//! SSH servers the workshop can reach, as medousa-home's Connection lists
//! them. The workshop keeps the keys and runs `ssh`; nothing is installed on
//! the server. A server is added only after its host keys are read and the
//! person trusts their fingerprints, then the connection is tested at once.
use super::ssh_transfer as transfer;
use medousa_sdk::MedousaClient;
use serde_json::{Value, json};
use std::collections::HashMap;

/// The add form's text fields.
pub(crate) const FIELDS: [&str; 5] = ["ssh.name", "ssh.host", "ssh.user", "ssh.port", "ssh.key"];

/// A saved server, as the workshop summarises it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    /// Medousa agents may run commands on it.
    pub agents: bool,
    pub grants: Option<Vec<transfer::Grant>>,
    pub policy: Option<transfer::Policy>,
    pub policy_revision: Option<String>,
}

impl Target {
    pub(super) fn parse(v: &Value) -> Option<Self> {
        let host = v["host"].as_str()?.to_string();
        Some(Self {
            id: v["target_id"].as_str()?.into(),
            name: v["name"].as_str().unwrap_or(&host).into(),
            port: v["port"].as_u64().and_then(|p| u16::try_from(p).ok())?,
            username: v["username"].as_str()?.into(),
            agents: v["agent_access"].as_bool().unwrap_or(false),
            grants: serde_json::from_value(v["transfer_grants"].clone()).ok(),
            policy: serde_json::from_value(v["transfer_policy"].clone()).ok(),
            policy_revision: v["transfer_policy_revision"]
                .as_str()
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
            host,
        })
    }
    pub fn supports_policy_updates(&self) -> bool {
        self.policy.is_some() && self.policy_revision.as_ref().is_some_and(|r| !r.is_empty())
    }
    /// `user@host`, with the port when it isn't the usual one.
    pub fn address(&self) -> String {
        let port = if self.port == 22 {
            String::new()
        } else {
            format!(":{}", self.port)
        };
        format!("{}@{}{port}", self.username, self.host)
    }
    /// The terminal's view of it, to open a pane on.
    pub fn server(&self) -> crate::terminal::Server {
        crate::terminal::Server {
            id: self.id.clone(),
            name: self.name.clone(),
            address: self.address(),
        }
    }
}

/// What a server's host keys were read as, and for which address: a
/// different host or port must be checked again before it is trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inspection {
    pub host: String,
    pub port: u16,
    pub host_keys: Vec<String>,
    pub fingerprints: Vec<String>,
}

impl Inspection {
    /// Whether these keys were read from where `c` points.
    pub fn matches(&self, c: &Config) -> bool {
        self.host == c.host && self.port == c.port
    }
}

/// A change on a saved server, by its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Test(String),
    Agents(String, bool),
    Remove(String),
    Transfers(transfer::Change),
}

impl Op {
    pub fn id(&self) -> &str {
        match self {
            Op::Test(id) | Op::Agents(id, _) | Op::Remove(id) => id,
            Op::Transfers(change) => &change.target.id,
        }
    }
}

/// The add form: whether agents may use the server, its host keys once
/// read, the check or save in flight, and what went wrong.
#[derive(Clone, Debug, Default)]
pub(crate) struct Form {
    pub agents: bool,
    pub inspection: Option<Inspection>,
    pub checking: Option<u64>,
    pub saving: Option<u64>,
    pub note: String,
}

/// Everything the SSH part of Connection shows and has in flight.
#[derive(Debug, Default)]
pub(crate) struct Panel {
    pub targets: Option<Result<Vec<Target>, String>>,
    pub reading: Option<u64>,
    /// A change in flight on a saved server.
    pub busy: Option<(u64, Op)>,
    /// The server a Remove waits on a second press for.
    pub confirm: Option<String>,
    pub form: Option<Form>,
    /// The last outcome, and whether it went well.
    pub note: Option<(String, bool)>,
    pub selected: Option<String>,
    pub local_kind: transfer::PathKind,
    pub remote_kind: transfer::PathKind,
    pub direction: transfer::RuleDirection,
    pub review: Option<transfer::Change>,
}

impl Panel {
    pub fn find(&self, id: &str) -> Option<&Target> {
        self.targets
            .as_ref()?
            .as_ref()
            .ok()?
            .iter()
            .find(|t| t.id == id)
    }
    /// The name a server goes by in a note, even once it is gone.
    pub fn name(&self, id: &str) -> String {
        self.find(id)
            .map_or_else(|| "the server".into(), |t| t.name.clone())
    }
}

/// A server as typed, checked as the workshop will check it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub identity_file: Option<String>,
    pub agents: bool,
}

impl Config {
    fn json(&self) -> Value {
        json!({
            "name": self.name,
            "host": self.host,
            "port": self.port,
            "username": self.username,
            "identity_file": self.identity_file,
            "agent_access": self.agents,
        })
    }
}

/// Reads the form. `user@host` typed as the host fills an empty username.
pub(crate) fn config(
    drafts: &HashMap<&'static str, String>,
    agents: bool,
) -> Result<Config, String> {
    let get = |k| drafts.get(k).map_or("", |v: &String| v.trim());
    let mut host = get("ssh.host").to_string();
    let mut username = get("ssh.user").to_string();
    if let Some((user, rest)) = host.split_once('@') {
        if !username.is_empty() && username != user {
            return Err("Put the username in its own field, not in the host.".into());
        }
        username = user.to_string();
        host = rest.to_string();
    }
    let name = match get("ssh.name") {
        "" => host.clone(),
        name => name.to_string(),
    };
    if host.is_empty() {
        return Err("Enter the server’s hostname or IP address.".into());
    }
    if host.len() > 253
        || host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
    {
        return Err("Use a plain hostname or IP address, without SSH options.".into());
    }
    if username.is_empty() {
        return Err("Enter the username to sign in as.".into());
    }
    if username.len() > 64
        || username.starts_with('-')
        || !username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("Usernames use letters, numbers, dots, hyphens and underscores.".into());
    }
    if name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("Keep the name under 80 characters.".into());
    }
    let port = match get("ssh.port") {
        "" => 22,
        p => p
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("The port is a number from 1 to 65535.")?,
    };
    let identity_file = match get("ssh.key") {
        "" => None,
        path if path.starts_with('/') && !path.chars().any(char::is_control) => {
            Some(path.to_string())
        }
        _ => return Err("The key path is a full path on the workshop, starting with /.".into()),
    };
    Ok(Config {
        name,
        host,
        port,
        username,
        identity_file,
        agents,
    })
}

/// The workshop's reason, without the transport's wrapping.
pub(crate) fn reason(e: impl std::fmt::Display) -> String {
    let e = e.to_string();
    let e = e.strip_prefix("http error: ").unwrap_or(&e);
    // "400 Bad Request: why" → "why"
    let e = match e.split_once(": ") {
        Some((status, why)) if status.starts_with(|c: char| c.is_ascii_digit()) => why,
        _ => e,
    };
    let e = e.trim();
    let mut chars = e.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "The workshop didn’t say why".into(),
    }
}

pub(crate) async fn list(client: &MedousaClient) -> Result<Vec<Target>, String> {
    let v: Value = client.http().get("/v1/ssh/targets").await.map_err(reason)?;
    let targets = v["targets"]
        .as_array()
        .ok_or("The workshop sent a malformed server list")?;
    let mut out: Vec<Target> = targets.iter().filter_map(Target::parse).collect();
    out.sort_by_key(|t| t.name.to_lowercase());
    Ok(out)
}

/// Reads the server's host keys, through the workshop that will connect.
pub(crate) async fn inspect(client: &MedousaClient, config: &Config) -> Result<Inspection, String> {
    let v: Value = client
        .http()
        .post("/v1/ssh/inspect", &config.json())
        .await
        .map_err(reason)?;
    let strings = |k: &str| -> Vec<String> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (host_keys, fingerprints) = (strings("host_keys"), strings("fingerprints"));
    if host_keys.is_empty() {
        return Err("The server offered no host keys to check.".into());
    }
    Ok(Inspection {
        host: config.host.clone(),
        port: config.port,
        host_keys,
        fingerprints,
    })
}

/// Saves the server, trusting `host_keys`; gives its id.
pub(crate) async fn save(
    client: &MedousaClient,
    config: &Config,
    host_keys: &[String],
) -> Result<String, String> {
    let v: Value = client
        .http()
        .post(
            "/v1/ssh/targets",
            &json!({"config": config.json(), "host_keys": host_keys}),
        )
        .await
        .map_err(reason)?;
    v["target_id"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| "The workshop didn’t confirm the server was saved.".into())
}

pub(crate) async fn set_agents(client: &MedousaClient, id: &str, on: bool) -> Result<(), String> {
    client
        .http()
        .post::<Value, _>(
            &format!("/v1/ssh/targets/{}/access", urlencoding::encode(id)),
            &json!({"enabled": on}),
        )
        .await
        .map(drop)
        .map_err(reason)
}

/// Signs in and runs `true`, so keys and the trusted host key are proven.
pub(crate) async fn test(client: &MedousaClient, id: &str) -> Result<(), String> {
    client
        .http()
        .post::<Value, _>("/v1/ssh/test", &json!({"target_id": id}))
        .await
        .map(drop)
        .map_err(reason)
}

pub(crate) async fn remove(client: &MedousaClient, id: &str) -> Result<(), String> {
    client
        .http()
        .delete::<Value>(&format!("/v1/ssh/targets/{}", urlencoding::encode(id)))
        .await
        .map(drop)
        .map_err(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drafts(pairs: &[(&'static str, &str)]) -> HashMap<&'static str, String> {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn a_typed_server_is_checked_like_the_workshop_checks_it() {
        let c = config(
            &drafts(&[("ssh.host", " media.local "), ("ssh.user", "dee")]),
            true,
        )
        .unwrap();
        assert_eq!(c.name, "media.local", "the host names an unnamed server");
        assert_eq!(c.port, 22);
        assert_eq!(c.identity_file, None);
        let c = config(
            &drafts(&[("ssh.host", "dee@10.0.0.4"), ("ssh.port", "2222")]),
            false,
        )
        .unwrap();
        assert_eq!(
            (c.username.as_str(), c.host.as_str(), c.port),
            ("dee", "10.0.0.4", 2222)
        );
        for bad in [
            drafts(&[("ssh.user", "dee")]),
            drafts(&[("ssh.host", "-oProxyCommand=x"), ("ssh.user", "dee")]),
            drafts(&[("ssh.host", "box"), ("ssh.user", "dee;rm")]),
            drafts(&[("ssh.host", "box"), ("ssh.user", "dee"), ("ssh.port", "0")]),
            drafts(&[
                ("ssh.host", "box"),
                ("ssh.user", "dee"),
                ("ssh.key", "~/.ssh/id"),
            ]),
            drafts(&[("ssh.host", "ann@box"), ("ssh.user", "dee")]),
        ] {
            assert!(config(&bad, true).is_err(), "{bad:?} refused");
        }
    }

    #[test]
    fn the_workshops_reason_is_kept_and_its_wrapping_dropped() {
        assert_eq!(
            reason("http error: 400 Bad Request: server did not return SSH host keys"),
            "Server did not return SSH host keys"
        );
        assert_eq!(reason("connection refused"), "Connection refused");
    }

    #[test]
    fn a_summary_reads_with_its_usual_port_left_out() {
        let t = Target::parse(&json!({"target_id":"ssh-1","name":"Box","host":"box",
            "port":22,"username":"dee","agent_access":true}))
        .unwrap();
        assert_eq!(t.address(), "dee@box");
        let t = Target { port: 2200, ..t };
        assert_eq!(t.server().address, "dee@box:2200");
    }
}
