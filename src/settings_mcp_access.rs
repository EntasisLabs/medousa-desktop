//! Server access presets for the gateway's effect allowlist. Plain effects
//! retain their existing daemon policy. Older gateways reject qualified effects.
use medousa_desktop_host::mcp;
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Default,
    Read,
    Ask,
    Full,
    Custom,
}

impl Access {
    pub const CHOICES: [Self; 4] = [Self::Default, Self::Read, Self::Ask, Self::Full];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Read => "Read only",
            Self::Ask => "Ask before changes",
            Self::Full => "Full access",
            Self::Custom => "Custom",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Default => "Use the workshop’s usual approval rules.",
            Self::Read => {
                "Only tools classified as reads can run. This blocks multipurpose tools that can also make changes."
            }
            Self::Ask => "Ask before running tools that can make changes.",
            Self::Full => {
                "Allow enabled tools in chat without MCP prompts, including purchases and deletions."
            }
            Self::Custom => {
                "This server has a custom list of permitted actions. Saving a preset replaces that list."
            }
        }
    }

    fn effects(self) -> Option<&'static [&'static str]> {
        Some(match self {
            Self::Default => &["external_read", "external_write", "external_side_effect"],
            Self::Read => &["external_read"],
            Self::Ask => &[
                "external_read",
                "external_write:ask",
                "external_side_effect:ask",
            ],
            Self::Full => &[
                "external_read:allow",
                "external_write:allow",
                "external_side_effect:allow",
            ],
            Self::Custom => return None,
        })
    }

    pub fn current(effects: &[String]) -> Self {
        Self::CHOICES
            .into_iter()
            .find(|mode| {
                let preset = mode.effects().unwrap();
                preset.len() == effects.len()
                    && preset
                        .iter()
                        .all(|name| effects.iter().any(|e| e.eq_ignore_ascii_case(name)))
            })
            .unwrap_or(Self::Custom)
    }
}

// Edit just this server. Preserve comments, other servers and fields unknown
// to this version of the desktop host.
fn update(raw: &str, id: &str, before: Access, after: Access) -> Result<String, String> {
    let mut doc = raw
        .parse::<toml_edit::Document>()
        .map_err(|_| "Invalid MCP configuration")?;
    let servers = doc
        .get_mut("servers")
        .and_then(|v| v.as_array_of_tables_mut())
        .ok_or("No MCP servers configured")?;
    let mut matches = servers.iter_mut().filter(|s| {
        s.get("id")
            .and_then(|v| v.as_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(id))
    });
    let server = matches.next().ok_or("Server no longer exists")?;
    if matches.next().is_some() {
        return Err("Duplicate MCP server ID".into());
    }
    drop(matches);
    let current = match server.get("allowed_effect_classes") {
        None => Access::Default,
        Some(value) => {
            let effects = value
                .as_array()
                .ok_or("Invalid server permissions")?
                .iter()
                .map(|v| v.as_str().map(String::from).ok_or("Invalid permission"))
                .collect::<Result<Vec<_>, _>>()?;
            Access::current(&effects)
        }
    };
    if current != before {
        return Err("Server permissions changed. Reopen Tools and try again.".into());
    }
    let effects = after.effects().ok_or("Choose a permission level")?;
    server["allowed_effect_classes"] =
        toml_edit::value(effects.iter().copied().collect::<toml_edit::Array>());
    Ok(doc.to_string())
}

pub fn save(id: &str, before: Access, after: Access) -> Result<(), String> {
    if !mcp::uses_local_config() {
        return Err("This workshop manages its own MCP servers.".into());
    }
    let (_, path) = mcp::load_config()?;
    let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let updated = update(&raw, id, before, after)?;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("Invalid MCP config path")?)
        .map_err(|e| e.to_string())?;
    file.write_all(updated.as_bytes())
        .map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    if std::fs::read_to_string(&path).map_err(|e| e.to_string())? != raw {
        return Err("MCP configuration changed. Reopen Tools and try again.".into());
    }
    file.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_change_only_the_selected_server_and_can_be_revoked() {
        let raw = r#"[[servers]]
id = "one"
disabled_tools = ["delete"]
# preserve
[[servers]]
id = "two"
allowed_effect_classes = ["external_read"]
"#;
        let full = update(raw, "one", Access::Default, Access::Full).unwrap();
        assert!(full.contains("external_side_effect:allow"));
        assert!(full.contains("# preserve"));
        assert!(full.contains("disabled_tools = [\"delete\"]"));
        assert!(full.ends_with("allowed_effect_classes = [\"external_read\"]\n"));
        assert!(update(&full, "one", Access::Read, Access::Full).is_err());
        let ask = update(&full, "one", Access::Full, Access::Ask).unwrap();
        assert!(ask.contains("external_write:ask") && !ask.contains(":allow"));
        let read = update(&ask, "one", Access::Ask, Access::Read).unwrap();
        assert!(!read.contains("external_write"));
        assert!(update(&read, "missing", Access::Read, Access::Full).is_err());
        assert!(update(&raw.repeat(2), "one", Access::Default, Access::Full).is_err());
    }
}
