//! What the notes library can be narrowed and grouped by: medousa-home's
//! groups (folder prefixes), kinds and tags.
use super::*;

/// Built-in groups, as in medousa-home's `vaultSpaces.ts`.
pub(super) const GROUPS: &[(&str, &str)] = &[
    ("Journal", "journal/"),
    ("Projects", "projects/"),
    ("Finance", "finance/"),
    ("Inbox", "inbox/"),
    ("Other", OTHER),
];
/// Every note outside the other groups. No path starts with it.
const OTHER: &str = "//other";

pub(super) fn in_group(group: Option<&str>, path: &str) -> bool {
    match group {
        None => true,
        Some(OTHER) => !GROUPS.iter().any(|(_, prefix)| path.starts_with(prefix)),
        Some(prefix) => path.starts_with(prefix),
    }
}
pub(super) fn group_name(group: Option<&str>) -> &'static str {
    GROUPS
        .iter()
        .find(|(_, prefix)| Some(*prefix) == group)
        .map_or("All notes", |(name, _)| *name)
}

/// Kinds in medousa-home's browse order.
const KINDS: &[&str] = &[
    "Daily", "Project", "Ledger", "Workbook", "Sheet", "Board", "Slides", "Drawing", "Resume",
    "Inbox", "Bug", "Note",
];
/// `vaultFrontmatter.ts::resolveKind`: the stated kind, else the folder's.
pub(super) fn kind(path: &str, stated: &str) -> &'static str {
    let stated = stated.trim().to_lowercase();
    match stated.as_str() {
        "" => kind_of_path(path),
        "daily" | "journal" => "Daily",
        "project" | "projects" => "Project",
        "ledger" | "finance" => "Ledger",
        "workbook" | "workbooks" => "Workbook",
        "sheet" | "sheets" => "Sheet",
        "board" | "boards" => "Board",
        "slides" | "deck" | "presentation" => "Slides",
        "draw" | "drawing" | "sketch" => "Drawing",
        "resume" | "cv" | "curriculum" => "Resume",
        "inbox" | "capture" => "Inbox",
        "bug" | "bugs" => "Bug",
        _ => "Note",
    }
}
fn kind_of_path(path: &str) -> &'static str {
    match path.split_once('/').map_or("", |(folder, _)| folder) {
        "journal" => "Daily",
        "projects" => "Project",
        "finance" => "Ledger",
        "workbooks" if path.ends_with("/_workbook.md") => "Workbook",
        "workbooks" => "Sheet",
        "boards" => "Board",
        "slides" | "decks" => "Slides",
        "drawings" | "draw" => "Drawing",
        "resumes" | "cv" => "Resume",
        "inbox" => "Inbox",
        "bugs" => "Bug",
        _ => "Note",
    }
}

/// Tags Medousa writes itself; they list after the user's own.
fn workshop_tag(tag: &str) -> bool {
    matches!(tag, "medousa" | "vault" | "session")
        || tag.starts_with("profile:")
        || tag.starts_with("chat:")
}

/// One collapsible heading in the Tags and Kind views.
pub(super) struct Section {
    /// Disclosure identity, distinct from any folder's.
    pub key: String,
    pub label: String,
    pub notes: Vec<VaultNoteSummary>,
}
pub(super) fn sections(browse: Browse, notes: &[VaultNoteSummary]) -> Vec<Section> {
    let mut sections = match browse {
        Browse::Kind => KINDS
            .iter()
            .map(|name| Section {
                key: format!("kind:{name}"),
                label: (*name).into(),
                notes: notes
                    .iter()
                    .filter(|n| kind(&sources::path(&n.path), &n.kind) == *name)
                    .cloned()
                    .collect(),
            })
            .filter(|s| !s.notes.is_empty())
            .collect(),
        Browse::Tags => by_tag(notes),
        _ => vec![],
    };
    for section in &mut sections {
        section.notes.sort_by(|a, b| {
            a.title
                .to_lowercase()
                .cmp(&b.title.to_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        });
    }
    sections
}
fn by_tag(notes: &[VaultNoteSummary]) -> Vec<Section> {
    // Spelling differs between vaults; one tag is one heading regardless.
    let mut tags = std::collections::BTreeMap::<(bool, String), Section>::new();
    for note in notes {
        let mut seen = std::collections::HashSet::new();
        for tag in note.tags.iter().map(|t| t.trim()) {
            let folded = tag.to_lowercase();
            if folded.is_empty() || !seen.insert(folded.clone()) {
                continue;
            }
            tags.entry((workshop_tag(&folded), folded.clone()))
                .or_insert_with(|| Section {
                    key: format!("tag:{folded}"),
                    label: format!("#{tag}"),
                    notes: vec![],
                })
                .notes
                .push(note.clone());
        }
    }
    tags.into_values().collect()
}

/// Headings that start open: each vault, and the everyday kinds.
fn opens_by_default(key: &str) -> bool {
    matches!(
        key,
        "group:kind:Daily" | "group:kind:Project" | "group:kind:Note"
    ) || sources::vault_folder(key)
}
/// `expanded` holds the rows whose disclosure differs from their default.
pub(super) fn is_open(n: &Notes, key: &str) -> bool {
    n.expanded.contains(key) != opens_by_default(key)
}
pub(super) fn set_open(n: &mut Notes, key: String, open: bool) -> bool {
    if open != opens_by_default(&key) {
        n.expanded.insert(key)
    } else {
        n.expanded.remove(&key)
    }
}
