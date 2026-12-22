//! Exact file grant metadata for daemon eee3138e5. The pinned desktop SDK
//! predates these types; keep the wire shape here until the SDK is updated.
use super::ssh::{self, Target};
use medousa_sdk::MedousaClient;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub const LIMIT: u64 = 512 * 1024 * 1024;
pub const FIELDS: [&str; 4] = [
    "transfer.local",
    "transfer.remote",
    "transfer.size",
    "transfer.digest",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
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

impl Grant {
    pub fn validate(&self) -> Result<(), String> {
        validate_path(&self.local_path)?;
        validate_path(&self.remote_path)?;
        if self.size_bytes > LIMIT {
            return Err("Exact byte count must be at most 512 MiB.".into());
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("Enter the exact 64-character lowercase SHA-256 digest.".into());
        }
        Ok(())
    }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub path: String,
    pub metadata: Option<(u64, String)>,
}

// Open the selected file exactly as the daemon does: pinned directory handles,
// no symlink traversal, no special files, no hard links, bounded reads.
fn inspect(path: &Path, direction: Direction) -> Result<Picked, String> {
    use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
    use cap_std::{
        ambient_authority,
        fs::{Dir, OpenOptions},
    };
    let raw = path.to_str().ok_or("File path is not UTF-8.")?;
    validate_path(raw)?;
    let mut parts = raw[1..].split('/').peekable();
    let mut parent = Dir::open_ambient_dir("/", ambient_authority()).map_err(ssh::reason)?;
    let leaf = loop {
        let part = parts.next().expect("validated nonempty path");
        if parts.peek().is_none() {
            break part;
        }
        parent = parent.open_dir_nofollow(part).map_err(|e| format!("Choose real directories without symlinks (copy the exact file to a private regular directory if needed): {e}"))?;
    };
    let metadata = if direction == Direction::Upload {
        let m = parent.symlink_metadata(leaf).map_err(ssh::reason)?;
        if !m.is_file() {
            return Err("Choose a regular file without symlinks or hard links.".into());
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        #[cfg(unix)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = parent.open_with(leaf, &options).map_err(ssh::reason)?;
        let m = file.metadata().map_err(ssh::reason)?;
        if !m.is_file() || m.nlink() != 1 {
            return Err("Choose a regular file without symlinks or hard links.".into());
        }
        if m.len() > LIMIT {
            return Err("File exceeds 512 MiB.".into());
        }
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(ssh::reason)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > LIMIT {
                return Err("File exceeds 512 MiB.".into());
            }
            hash.update(&buf[..n]);
        }
        Some((size, format!("{:x}", hash.finalize())))
    } else {
        match parent.symlink_metadata(leaf) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(
                    "Choose a new destination filename; existing files cannot be overwritten."
                        .into(),
                );
            }
        }
        None
    };
    Ok(Picked {
        path: path.to_str().unwrap().into(),
        metadata,
    })
}

pub fn is_loopback(origin: &str) -> bool {
    reqwest::Url::parse(origin)
        .ok()
        .is_some_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}

pub async fn pick(client: &MedousaClient, direction: Direction) -> Result<Option<Picked>, String> {
    // A native picker is on this device, not on a remote workshop.
    if !cfg!(unix) || !is_loopback(client.base_url()) {
        return Err(
            "The connected workshop is remote; enter its exact file metadata instead.".into(),
        );
    }
    let dialog = rfd::AsyncFileDialog::new();
    let selected = match direction {
        Direction::Upload => {
            dialog
                .set_title("Select exact upload source")
                .pick_file()
                .await
        }
        Direction::Download => {
            dialog
                .set_title("Choose new download destination")
                .save_file()
                .await
        }
    };
    let Some(selected) = selected else {
        return Ok(None);
    };
    let path = selected.path().to_owned();
    tokio::task::spawn_blocking(move || inspect(&path, direction))
        .await
        .map_err(ssh::reason)?
        .map(Some)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub target: Target,
    pub grants: Vec<Grant>,
}

impl Change {
    pub fn add(target: Target, grant: Grant) -> Result<Self, String> {
        grant.validate()?;
        let mut grants = target
            .grants
            .clone()
            .ok_or("Workshop did not report file grants; update or refresh it first.")?;
        if !target.agents {
            return Err("Enable agent access separately first.".into());
        }
        if grants.contains(&grant) {
            return Err("This exact file is already granted.".into());
        }
        if grants.len() >= 64 {
            return Err("A target supports at most 64 file grants.".into());
        }
        grants.push(grant);
        Ok(Self { target, grants })
    }
    pub fn revoke(target: Target, index: usize) -> Option<Self> {
        let mut grants = target.grants.clone()?;
        if index >= grants.len() {
            return None;
        }
        let revoked = grants[index].clone();
        grants.retain(|g| *g != revoked);
        Some(Self { target, grants })
    }
    fn body(&self) -> serde_json::Value {
        serde_json::json!({"enabled": self.target.agents, "transfer_grants": self.grants})
    }
}

pub async fn apply(client: &MedousaClient, change: Change) -> Result<(), String> {
    // The API replaces the entire array. Refuse changes to a stale review,
    // rather than merging unseen grants. No daemon CAS is available.
    let fresh = ssh::list(client).await?;
    if !fresh.contains(&change.target) {
        return Err("Target or grants changed since review. Refresh and review again.".into());
    }
    let response: serde_json::Value = client
        .http()
        .post(
            &format!(
                "/v1/ssh/targets/{}/access",
                urlencoding::encode(&change.target.id)
            ),
            &change.body(),
        )
        .await
        .map_err(ssh::reason)?;
    if response["ok"] != true {
        return Err("Workshop did not confirm the grant update; refresh before retrying.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grant(path: &str) -> Grant {
        Grant {
            direction: Direction::Upload,
            local_path: path.into(),
            remote_path: "/home/runner/archive.crate".into(),
            size_bytes: 3,
            sha256: "a".repeat(64),
        }
    }
    fn target(grants: Option<Vec<Grant>>) -> Target {
        Target {
            id: "ssh-test".into(),
            name: "Test".into(),
            host: "test".into(),
            username: "runner".into(),
            port: 22,
            agents: true,
            grants,
        }
    }
    #[test]
    fn exact_wire_replacement_preserves_other_grants() {
        let first = grant("/tmp/a.crate");
        let second = Grant {
            direction: Direction::Download,
            ..grant("/tmp/b.crate")
        };
        let change = Change::add(target(Some(vec![first.clone()])), second.clone()).unwrap();
        assert_eq!(
            change.body(),
            json!({"enabled":true,"transfer_grants":[{"direction":"upload","local_path":"/tmp/a.crate","remote_path":"/home/runner/archive.crate","size_bytes":3,"sha256":"a".repeat(64)}, {"direction":"download","local_path":"/tmp/b.crate","remote_path":"/home/runner/archive.crate","size_bytes":3,"sha256":"a".repeat(64)}]})
        );
        let t = target(Some(change.grants));
        assert_eq!(Change::revoke(t, 0).unwrap().grants, vec![second]);
        assert_eq!(
            Change::revoke(target(Some(vec![first.clone()])), 0)
                .unwrap()
                .body(),
            json!({"enabled":true,"transfer_grants":[]})
        );
        assert!(Change::add(target(None), first.clone()).is_err());
        assert!(Change::add(target(Some(vec![first.clone()])), first.clone()).is_err());
        assert!(
            Change::add(
                Target {
                    agents: false,
                    ..target(Some(vec![]))
                },
                first
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn refreshes_before_replacing_and_refuses_changed_grants() {
        use axum::{
            Json, Router,
            routing::{get, post},
        };
        use std::sync::{Arc, Mutex};
        let first = grant("/tmp/a.crate");
        let second = grant("/tmp/b.crate");
        let stored = Arc::new(Mutex::new(vec![first.clone()]));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let read = stored.clone();
        let write = writes.clone();
        let router = Router::new().route("/v1/ssh/targets", get(move || {
            let read = read.clone();
            async move { Json(json!({"targets":[{"target_id":"ssh-test","name":"Test","host":"test","port":22,"username":"runner","agent_access":true,"transfer_grants":*read.lock().unwrap()}]})) }
        })).route("/v1/ssh/targets/ssh-test/access", post(move |Json(body): Json<serde_json::Value>| {
            write.lock().unwrap().push(body);
            async { Json(json!({"ok":true})) }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = MedousaClient::new(format!("http://{}", listener.local_addr().unwrap()));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let change = Change::add(target(Some(vec![first.clone()])), second.clone()).unwrap();
        apply(&client, change.clone()).await.unwrap();
        assert_eq!(*writes.lock().unwrap(), vec![change.body()]);
        stored.lock().unwrap().push(grant("/tmp/another.crate"));
        assert!(
            apply(&client, change)
                .await
                .unwrap_err()
                .contains("changed since review")
        );
        assert_eq!(writes.lock().unwrap().len(), 1);
        server.abort();
    }

    #[test]
    fn canonical_paths_and_exact_content() {
        assert!(validate_path("/Users/operator/.cargo/registry/cache/index/archive.crate").is_ok());
        for path in [
            "", "/", "~/a", "C:/a", "//a", "/a//b", "/a/../b", "/a/./b", "/a/", "/é", "/a\\b",
            "/a?", "/NUL.txt", "/COM1", "/a.", "/a ", "/a\n",
        ] {
            assert!(validate_path(path).is_err(), "{path:?}");
        }
        assert!(validate_path(&format!("/{}", "a/".repeat(64) + "a")).is_err());
        assert!(validate_path(&format!("/{}", "a".repeat(1025))).is_err());
        let mut g = grant("/a");
        g.size_bytes = LIMIT;
        assert!(g.validate().is_ok());
        g.size_bytes += 1;
        assert!(g.validate().is_err());
        g.size_bytes = 0;
        g.sha256 = "A".repeat(64);
        assert!(g.validate().is_err());
    }
    #[cfg(unix)]
    #[test]
    fn picked_file_hashes_only_regular_sources_and_never_creates_destination() {
        let dir = tempfile::tempdir().unwrap();
        // macOS TMPDIR may contain /var; canonicalize the test root only.
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("archive.crate");
        std::fs::write(&file, b"abc").unwrap();
        let p = inspect(&file, Direction::Upload).unwrap();
        assert_eq!(
            p.metadata,
            Some((
                3,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()
            ))
        );
        let link = root.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(inspect(&link, Direction::Upload).is_err());
        let dir_link = root.join("dir-link");
        std::os::unix::fs::symlink(&root, &dir_link).unwrap();
        assert!(inspect(&dir_link.join("archive.crate"), Direction::Upload).is_err());
        let hard = root.join("hard");
        std::fs::hard_link(&file, &hard).unwrap();
        assert!(inspect(&file, Direction::Upload).is_err());
        assert!(inspect(&file, Direction::Download).is_err());
        let dest = root.join("new.crate");
        assert!(inspect(&dest, Direction::Download).is_ok());
        assert!(!dest.exists());
    }
}
