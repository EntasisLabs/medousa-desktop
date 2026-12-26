use super::*;
#[path = "notes_management_tests.rs"]
mod management_tests;
use serde_json::json;
fn fixture() -> App {
    let mut app = App::new();
    app.add_plugin(rndr_ui::UiPlugin);
    app.add_plugin(rndr_markdown_ui::MarkdownPlugin);
    let w = app.world_mut();
    let parent = w.spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::row()
    },));
    mount(w, parent);
    app
}
fn response(path: &str, content: &str, token: Option<&str>) -> VaultNoteContentResponse {
    serde_json::from_value(json!({"note":{"path":path,"title":path,"byte_size":content.len(),"content_hash":"hash","modified_at_utc":"2026-01-01T00:00:00Z","created_at_utc":"2026-01-01T00:00:00Z","tags":[],"wikilinks_out":[],"backlinks":[],"kind":"note"},"content":content,"note_version":token})).unwrap()
}
fn click(w: &mut World, a: Action) {
    let id = next();
    w.resource_mut::<Notes>().unwrap().actions.insert(id, a);
    assert!(action(w, &HostIntent::Command(id)));
}
fn load(w: &mut World, path: &str, content: &str, token: Option<&str>) {
    click(w, Action::Open(path.into()));
    let c = drain_commands(w).pop().unwrap();
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Ok(Response::Loaded(response(path, content, token))),
        },
    );
}
fn edit(w: &mut World, path: &str, content: &str) {
    let id = w.resource::<Notes>().unwrap().views[path].document;
    let d = w
        .resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap();
    d.reload(d.revision(), content).unwrap();
    tick(w);
}
fn write(path: &str, content: Option<&str>, token: Option<&str>) -> VaultWriteResponse {
    let loaded = response(path, "", token);
    VaultWriteResponse {
        note: loaded.note,
        content: content.map(str::to_owned),
        note_version: loaded.note_version,
        created: false,
        vault_generation: None,
    }
}
#[test]
fn source_rebind_rejects_dirty_buffers_and_pending_saves_without_replacing_documents() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "saved", Some("v1"));
    let document = w.resource::<Notes>().unwrap().views["a.md"].document;
    assert!(can_rebind(w));
    edit(w, "a.md", "keep this unsaved draft");
    assert!(!can_rebind(w));
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"].document,
        document
    );
    click(w, Action::Save);
    assert!(
        !can_rebind(w),
        "uncertain or pending saves must not be rebound"
    );
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"].document,
        document
    );
}

#[test]
fn retained_editors_keep_distinct_drafts_history_and_entities() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("a-v1"));
    edit(w, "a.md", "draft alpha");
    let a = w.resource::<Notes>().unwrap().views["a.md"].handle;
    load(w, "b.md", "beta", Some("b-v1"));
    edit(w, "b.md", "draft beta");
    assert!(w.has::<Hidden>(a.root));
    click(w, Action::Open("a.md".into()));
    assert!(drain_commands(w).is_empty());
    assert_eq!(w.resource::<Notes>().unwrap().views["a.md"].handle, a);
    click(w, Action::ToggleSource);
    assert!(!w.has::<Hidden>(a.root));
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "draft alpha"
    );
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("b.md")
            .unwrap()
            .content,
        "draft beta"
    );
}
#[test]
fn save_fences_duplicate_actions_and_preserves_inflight_edits() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("opaque-v1"));
    edit(w, "a.md", "first edit");
    click(w, Action::Save);
    click(w, Action::Save);
    let commands = drain_commands(w);
    assert_eq!(commands.len(), 1);
    let c = commands[0].clone();
    assert!(
        matches!(&c.operation,Operation::Save{token,content,..} if token=="opaque-v1" && content=="first edit")
    );
    edit(w, "a.md", "newer edit");
    apply(
        w,
        NoteUpdate {
            command: c.clone(),
            result: Ok(Response::Saved(write(
                "a.md",
                Some("canonical first edit"),
                Some("opaque-v2"),
            ))),
        },
    );
    let b = w.resource::<Notes>().unwrap().core.get("a.md").unwrap();
    assert_eq!(b.content, "newer edit");
    assert_eq!(b.baseline_content, "canonical first edit");
    assert!(b.dirty);
    assert_eq!(b.content_hash.as_deref(), Some("opaque-v2"));
    // Duplicate terminal delivery cannot roll back a later local revision.
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Ok(Response::Saved(write("a.md", Some("stale"), Some("stale")))),
        },
    );
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "newer edit"
    );
}
#[test]
fn canonical_save_response_updates_editor_when_no_newer_edits() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", None);
    edit(w, "a.md", "draft");
    click(w, Action::Save);
    let c = drain_commands(w).pop().unwrap();
    assert!(matches!(&c.operation,Operation::Save{token,..} if token=="hash"));
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Ok(Response::Saved(write(
                "a.md",
                Some("canonical"),
                Some("v2"),
            ))),
        },
    );
    let n = w.resource::<Notes>().unwrap();
    assert!(!n.core.get("a.md").unwrap().dirty);
    assert_eq!(
        w.resource::<SourceDocuments>()
            .unwrap()
            .get(n.views["a.md"].document)
            .unwrap()
            .text(),
        "canonical"
    );
}
#[test]
fn conflict_and_unknown_outcome_never_discard_or_blindly_retry() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    edit(w, "a.md", "my edits");
    click(w, Action::Save);
    let c = drain_commands(w).pop().unwrap();
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Err("precondition failed or connection lost".into()),
        },
    );
    click(w, Action::Save);
    assert!(drain_commands(w).is_empty());
    click(w, Action::Check);
    let c = drain_commands(w).pop().unwrap();
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Ok(Response::Loaded(response(
                "a.md",
                "agent edits",
                Some("v2"),
            ))),
        },
    );
    let b = w.resource::<Notes>().unwrap().core.get("a.md").unwrap();
    assert!(b.conflict);
    assert_eq!(b.content, "my edits");
    click(w, Action::Save);
    assert!(drain_commands(w).is_empty());
    click(w, Action::Acknowledge);
    click(w, Action::Save);
    assert!(
        matches!(&drain_commands(w)[0].operation,Operation::Save{content,token,..} if content=="my edits" && token=="v2")
    );
}
#[test]
fn checking_unchanged_disk_keeps_draft_without_false_conflict() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    edit(w, "a.md", "draft");
    click(w, Action::Check);
    let c = drain_commands(w).pop().unwrap();
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Ok(Response::Loaded(response("a.md", "alpha", Some("v2")))),
        },
    );
    let b = w.resource::<Notes>().unwrap().core.get("a.md").unwrap();
    assert!(!b.conflict);
    assert!(b.dirty);
    assert_eq!(b.content, "draft");
    assert_eq!(b.content_hash.as_deref(), Some("v2"));
}
#[test]
fn load_results_keep_original_note_identity_when_selection_moves() {
    let mut app = fixture();
    let w = app.world_mut();
    click(w, Action::Open("a.md".into()));
    let a = drain_commands(w).pop().unwrap();
    load(w, "b.md", "beta", Some("b-v1"));
    apply(
        w,
        NoteUpdate {
            command: a.clone(),
            result: Ok(Response::Loaded(response("a.md", "alpha", Some("a-v1")))),
        },
    );
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("b.md")
    );
    assert!(w.has::<Hidden>(w.resource::<Notes>().unwrap().views["a.md"].handle.root));
    apply(
        w,
        NoteUpdate {
            command: a,
            result: Ok(Response::Loaded(response("a.md", "stale", Some("stale")))),
        },
    );
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "alpha"
    );
}
#[test]
fn activation_and_pagination_are_explicit_and_fenced() {
    let mut app = fixture();
    let w = app.world_mut();
    assert!(drain_commands(w).is_empty());
    activate(w);
    activate(w);
    let commands = drain_commands(w);
    assert_eq!(commands.len(), 1);
    let identity = commands[0].clone();
    assert!(matches!(
        identity.operation,
        Operation::Manage(management::Command::Identity)
    ));
    apply(
        w,
        NoteUpdate {
            command: identity,
            result: Ok(Response::Managed(
                serde_json::to_value(medousa_types::VaultRootsResponse {
                    active_root_id: "vault-a".into(),
                    roots: vec![],
                })
                .unwrap(),
            )),
        },
    );
    assert_eq!(
        w.resource::<Notes>().unwrap().core.workshop_scope_id(),
        "vault-a"
    );
    let c = drain_commands(w).pop().unwrap();
    let page = VaultNotesListResponse {
        notes: vec![],
        vault_generation: Some(7),
        next_cursor: Some("next".into()),
        truncated: false,
        reset_required: false,
    };
    apply(
        w,
        NoteUpdate {
            command: c.clone(),
            result: Ok(Response::List(page)),
        },
    );
    assert!(drain_commands(w).is_empty());
    click(w, Action::More);
    let more = drain_commands(w).pop().unwrap();
    assert!(
        matches!(more.operation,Operation::List{cursor:Some(ref cursor),generation:Some(7)} if cursor=="next")
    );
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Err("stale duplicate".into()),
        },
    );
    assert!(w.resource::<Notes>().unwrap().list_error.is_empty());
}
#[test]
fn rich_markdown_uses_shared_session_and_preserves_frontmatter_bytes() {
    let mut app = fixture();
    let w = app.world_mut();
    let prefix = "\u{feff}---\r\ntitle: Keep me\r\ntags: [one, two]\r\n---\r\n";
    load(w, "a.md", &format!("{prefix}alpha"), Some("v1"));
    click(w, Action::Write);
    let (rich_id, rich_root, source_id) = {
        let v = &w.resource::<Notes>().unwrap().views["a.md"];
        (v.rich_document, v.rich.root, v.document)
    };
    assert!(!w.has::<Hidden>(rich_root));
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(rich_id)
        .unwrap()
        .move_caret(0, 5)
        .unwrap();
    click(w, Action::Format(MarkdownCommand::Strong));
    let expected = format!("{prefix}**alpha**");
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        expected
    );
    assert_eq!(
        w.resource::<SourceDocuments>()
            .unwrap()
            .get(source_id)
            .unwrap()
            .text(),
        expected
    );
    click(w, Action::ToggleSource);
    assert!(w.has::<Hidden>(rich_root));
    click(w, Action::Write);
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"].rich_document,
        rich_id
    );
    assert_eq!(
        w.resource::<MarkdownDocuments>()
            .unwrap()
            .get(rich_id)
            .unwrap()
            .bytes(),
        "**alpha**"
    );
    click(w, Action::Save);
    assert!(matches!(drain_commands(w).pop().unwrap().operation,
        Operation::Save { content, token, .. } if content == expected && token == "v1"));
}
#[test]
fn source_and_rich_handoffs_preserve_drafts_and_independent_undo() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    click(w, Action::Write);
    let id = w.resource::<Notes>().unwrap().views["a.md"].rich_document;
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .move_caret(0, 5)
        .unwrap();
    click(w, Action::Format(MarkdownCommand::Strong));
    click(w, Action::Format(MarkdownCommand::Undo));
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "alpha"
    );
    click(w, Action::Format(MarkdownCommand::Redo));
    click(w, Action::ToggleSource);
    let source = w.resource::<Notes>().unwrap().views["a.md"].document;
    w.resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(source)
        .unwrap()
        .undo()
        .unwrap();
    tick(w);
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "alpha"
    );
    click(w, Action::Write);
    assert_eq!(
        w.resource::<MarkdownDocuments>()
            .unwrap()
            .get(id)
            .unwrap()
            .bytes(),
        "alpha"
    );
    load(w, "b.md", "beta", Some("b-v1"));
    click(w, Action::Open("a.md".into()));
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"].rich_document,
        id
    );
}
#[test]
fn rich_composition_blocks_mode_note_and_management_navigation() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    click(w, Action::Write);
    let (id, root) = {
        let v = &w.resource::<Notes>().unwrap().views["a.md"];
        (v.rich_document, v.rich.root)
    };
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .composition_start(0, 0)
        .unwrap();
    assert!(!can_deactivate(w));
    click(w, Action::ToggleSource);
    click(w, Action::Read);
    click(w, Action::Open("b.md".into()));
    let open = w.resource::<Notes>().unwrap().selected.clone().unwrap();
    click(w, Action::Manage(management::Action::CloseNote(open)));
    assert!(w.resource::<Notes>().unwrap().live);
    assert!(!w.has::<Hidden>(root));
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("a.md")
    );
    assert!(drain_commands(w).is_empty());
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .composition_cancel();
    assert!(can_deactivate(w));
    w.resource_mut::<Focus>().unwrap().entity = Some(root);
    click(w, Action::Open("b.md".into()));
    assert!(w.resource::<Focus>().unwrap().entity.is_none());
}
#[test]
fn rich_edits_during_save_remain_dirty_against_acknowledged_baseline() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    click(w, Action::Write);
    let id = w.resource::<Notes>().unwrap().views["a.md"].rich_document;
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .move_caret(0, 5)
        .unwrap();
    click(w, Action::Format(MarkdownCommand::Strong));
    click(w, Action::Save);
    let command = drain_commands(w).pop().unwrap();
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .edit(
            rndr_markdown::Command::Replace {
                start: 0,
                end: 9,
                text: "late draft".into(),
            },
            2000,
        )
        .unwrap();
    apply(
        w,
        NoteUpdate {
            command,
            result: Ok(Response::Saved(write(
                "a.md",
                Some("**alpha**"),
                Some("v2"),
            ))),
        },
    );
    let n = w.resource::<Notes>().unwrap();
    let b = n.core.get("a.md").unwrap();
    assert_eq!(b.content, "late draft");
    assert_eq!(b.baseline_content, "**alpha**");
    assert_eq!(b.content_hash.as_deref(), Some("v2"));
    assert!(b.dirty);
}
#[test]
fn shared_library_tree_preserves_nested_disclosure_through_search() {
    let mut app = fixture();
    let w = app.world_mut();
    let summary = |path: &str, title: &str| {
        let mut note = response(path, "", Some("v1")).note;
        note.title = title.into();
        serde_json::from_value::<VaultNoteSummary>(serde_json::to_value(note).unwrap()).unwrap()
    };
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    n.list = vec![
        summary("work/deep/a.md", "Alpha"),
        summary("work/b.md", "Beta"),
        summary("b.md", "Root"),
    ];
    n.browse = Browse::Folders;
    n.expanded.insert("work".into());
    let (nodes, expanded) = library_model(&mut n);
    assert_eq!(nodes.len(), 5);
    let work = n.tree_ids["folder:work"];
    let deep = n.tree_ids["folder:work/deep"];
    let alpha = n.tree_ids["note:work/deep/a.md"];
    assert_eq!(
        nodes.iter().find(|node| node.id == deep).unwrap().parent,
        Some(work)
    );
    assert_eq!(
        nodes.iter().find(|node| node.id == alpha).unwrap().parent,
        Some(deep)
    );
    assert_eq!(expanded, vec![work]);
    n.filter = "ALPHA".into();
    let (filtered, expanded) = library_model(&mut n);
    assert_eq!(filtered.len(), 3);
    assert_eq!(expanded, vec![work, deep]);
    assert_eq!(n.tree_paths.len(), 1);
    assert_eq!(n.expanded, std::collections::HashSet::from(["work".into()]));
    n.filter.clear();
    let (_, expanded) = library_model(&mut n);
    assert_eq!(expanded, vec![work]);
    assert_eq!(n.tree_ids["note:work/deep/a.md"], alpha);
    n.redraw = true;
    w.insert_resource(n);
    tick(w);
    let tree = w.resource::<Notes>().unwrap().tree.unwrap();
    assert_eq!(tree.node_count(w), 5);
    assert_eq!(tree.visible_count(w), 4);
}

#[test]
fn shared_library_keyboard_selection_snapshots_active_draft() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "first", Some("a-v1"));
    edit(w, "a.md", "retained first draft");
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    n.list = ["a.md", "b.md"]
        .iter()
        .map(|path| {
            serde_json::from_value::<VaultNoteSummary>(
                serde_json::to_value(response(path, "", Some("v1")).note).unwrap(),
            )
            .unwrap()
        })
        .collect();
    n.redraw = true;
    w.insert_resource(n);
    tick(w);
    let n = w.resource::<Notes>().unwrap();
    let tree = n.tree.unwrap().root;
    let target = n.tree_ids["note:b.md"];
    send(
        w,
        TreeEvent {
            tree,
            kind: TreeEventKind::Selected(Some(target)),
        },
    );
    app.update(); // Promote queued shared tree events before host Update.
    let w = app.world_mut();
    tick(w);
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("b.md")
    );
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "retained first draft"
    );
    assert!(
        drain_commands(w)
            .iter()
            .any(|c| matches!(&c.operation, Operation::Load(path) if path == "b.md"))
    );
}

#[test]
fn note_statistics_match_body_only_unicode_and_read_time_contract() {
    assert_eq!(note_statistics(""), "Empty note");
    assert_eq!(
        note_statistics("---\ntitle: ignored\n---\nhello 🌊"),
        "2 words · ~1 min read · 8 chars"
    );
    assert_eq!(
        note_statistics(&vec!["word"; 201].join(" ")),
        "201 words · ~2 min read · 1004 chars"
    );
}
#[test]
fn absent_save_token_blocks_write_at_model_boundary() {
    let mut n = Notes::default();
    n.selected = Some("a.md".into());
    n.core
        .dispatch(VaultBufferCommand::SeedBuffer {
            buffer: NoteBufferFact {
                path: "a.md".into(),
                content: "draft".into(),
                baseline_content: "base".into(),
                content_hash: None,
                title: "a".into(),
                dirty: true,
                content_revision: 1,
                conflict: false,
            },
        })
        .unwrap();
    n.save();
    assert!(n.queue.is_empty());
    assert!(n.errors.contains_key("a.md"));
}
#[test]
fn retained_source_undo_and_focus_do_not_leak_between_notes() {
    use rndr_core::editing::{EditOrigin, SourceSelection};
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    let (id, handle) = {
        let v = &w.resource::<Notes>().unwrap().views["a.md"];
        (v.document, v.handle)
    };
    let d = w
        .resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap();
    d.set_selection(SourceSelection { anchor: 0, head: 5 })
        .unwrap();
    d.replace_selections(d.revision(), "draft", EditOrigin::Host(17))
        .unwrap();
    tick(w);
    w.resource_mut::<Focus>().unwrap().entity = Some(handle.editor);
    load(w, "b.md", "beta", Some("b1"));
    assert!(w.resource::<Focus>().unwrap().entity.is_none());
    click(w, Action::Open("a.md".into()));
    let d = w
        .resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap();
    d.undo().unwrap();
    assert_eq!(d.text(), "alpha");
    d.redo().unwrap();
    assert_eq!(d.text(), "draft");
}
#[test]
fn reverting_conflicted_buffer_does_not_bypass_explicit_acknowledgement() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    edit(w, "a.md", "draft");
    click(w, Action::Check);
    let c = drain_commands(w).pop().unwrap();
    apply(
        w,
        NoteUpdate {
            command: c,
            result: Ok(Response::Loaded(response(
                "a.md",
                "agent edits",
                Some("v2"),
            ))),
        },
    );
    edit(w, "a.md", "alpha");
    edit(w, "a.md", "draft again");
    // Core clears its conflict flag when the draft returns to baseline, but
    // the adapter still requires acknowledging the externally changed bytes.
    assert!(
        !w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .conflict
    );
    click(w, Action::Save);
    assert!(drain_commands(w).is_empty());
    click(w, Action::Acknowledge);
    click(w, Action::Save);
    assert_eq!(drain_commands(w).len(), 1);
}

#[test]
fn reading_view_is_default_and_source_toggle_preserves_exact_document() {
    let mut app = fixture();
    let w = app.world_mut();
    let content = "---\ntags: [native, notes]\n---\n# Hello\n\n**Readable** document.";
    load(w, "hello.md", content, Some("version"));
    let v = &w.resource::<Notes>().unwrap().views["hello.md"];
    let (handle, preview, document) = (v.handle, v.preview, v.document);
    assert!(w.has::<Hidden>(handle.root));
    assert!(!w.has::<Hidden>(preview));
    assert_eq!(
        w.get::<MarkdownView>(preview).unwrap().source(),
        "# Hello\n\n**Readable** document."
    );
    click(w, Action::ToggleSource);
    assert!(!w.has::<Hidden>(handle.root));
    assert!(w.has::<Hidden>(preview));
    edit(w, "hello.md", "# New title\n\nLocal draft");
    click(w, Action::ToggleSource);
    assert_eq!(
        w.get::<MarkdownView>(preview).unwrap().source(),
        "# New title\n\nLocal draft"
    );
    click(w, Action::ToggleSource);
    assert_eq!(
        w.resource::<Notes>().unwrap().views["hello.md"].document,
        document
    );
    assert_eq!(
        w.resource::<SourceDocuments>()
            .unwrap()
            .get(document)
            .unwrap()
            .text(),
        "# New title\n\nLocal draft"
    );
    assert!(drain_commands(w).is_empty());
}

#[test]
fn frontmatter_is_hidden_only_when_delimited_and_never_mutates_source() {
    assert_eq!(document_body("---\ntags: []\n---\n# Note"), "# Note");
    assert_eq!(document_body("---\r\ntags: []\r\n---\r\n# Note"), "# Note");
    assert_eq!(
        document_body("---\nnot closed\n# Note"),
        "---\nnot closed\n# Note"
    );
    assert_eq!(document_body("Body\n---\nBody"), "Body\n---\nBody");
}

#[test]
#[ignore = "Explicit synthetic offscreen visual acceptance; writes verification PNGs"]
fn notes_visual_acceptance() {
    use std::sync::Arc;
    let mut app = crate::ui::app();
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    rndr_ui::apply_theme_bridge(
        app.world_mut(),
        rndr_ui::UiTheme {
            appearance: rndr_ui::Appearance::Dark,
            density: rndr_ui::Density::Compact,
            ..Default::default()
        },
    );
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    let text_color = visual::color(app.world(), visual::text());
    app.world_mut().insert_resource(MarkdownTheme {
        surface: Color::rgba(0., 0., 0., 0.),
        text: text_color,
        ..MarkdownTheme::default()
    });
    app.world_mut().insert_resource(Viewport::new(1200., 850.));
    let w = app.world_mut();
    let titles = [
        "Medousa backlog — Encrypted secret sharing via MCP",
        "rndr UI Library — Council Review",
        "What Makes a Great Code Editor",
        "Chinese Elm — Indoor Bonsai Care Guide",
        "Medousa fleet rollout — 2026-10-29",
        "Your Cache Hit Rate Is Killing Your Context",
        "Your Cache Optimization Is Damaging the Context Window",
        "Fleet recovery and retry repair",
        "Offline knowledge library",
        "Science, math and art starter kit",
    ];
    w.resource_mut::<Notes>().unwrap().list = titles
        .iter()
        .enumerate()
        .map(|(i, title)| {
            let mut note = response(&format!("Backlog/note-{i}.md"), "", Some("v1")).note;
            note.title = (*title).into();
            serde_json::from_value::<VaultNoteSummary>(serde_json::to_value(note).unwrap()).unwrap()
        })
        .collect();
    let body = "---\ntags: [backlog, mcp, security]\n---\n# Medousa backlog — Encrypted secret sharing via MCP\n\n- **Status:** Backlog / not implemented\n- **Captured:** 2026-10-29\n- **Source:** Pairing-ticket encryption workflow; user confirmed the local setup worked.\n\n## Outcome\n\nMake sharing a pairing ticket or other authorized secret from another agent to Medousa a native tool workflow, without plaintext secrets in chat or manual script/key/file exchange.\n\n## Proposed flow\n\n1. Medousa host creates a recipient encryption keypair in secure local storage.\n2. The sender invokes the proposed `encrypt_and_share_secret` tool with the authorized secret and recipient.\n3. The tool encrypts the payload and returns an opaque retrieval handle.\n\n**Key ownership:** Medousa host holds the private key. No private key or AES key is shared in chat.\n\n## Requirements / acceptance criteria\n\n- Preserve the existing ownership and approval boundaries.\n- Never expose plaintext to model context by default.\n";
    load(w, "Backlog/note-0.md", body, Some("v1"));
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for (width, height, suffix) in [
        (1200, 850, "wide"),
        (760, 540, "narrow"),
        (1200, 850, "light"),
        (760, 650, "light-zoom"),
    ] {
        publish_system_appearance(
            app.world_mut(),
            SystemAppearance {
                dark: Some(!suffix.starts_with("light")),
                ..Default::default()
            },
        );
        app.world_mut()
            .resource_mut::<rndr_ui::UiTheme>()
            .unwrap()
            .reading_scale = if suffix.ends_with("zoom") { 1.5 } else { 1. };
        app.world_mut()
            .insert_resource(Viewport::new(width as f32, height as f32));
        for _ in 0..4 {
            rndr_paint::frame(&mut app);
        }
        if suffix == "narrow" {
            // Exercise the breadcrumb focus chrome, not just its idle paint.
            let group = app
                .world()
                .resource::<Notes>()
                .unwrap()
                .actions
                .values()
                .find_map(|a| match a {
                    Action::Picker(Picker::Group, anchor) => Some(*anchor),
                    _ => None,
                })
                .unwrap();
            assert!(request_focus(app.world_mut(), group));
            rndr_paint::frame(&mut app);
        }
        let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
            exporter
                .render_frame(Some(world), frame, width, height, 1.)
                .unwrap()
        });
        image::save_buffer(
            format!("verification/native-notes-polish-{suffix}.png"),
            &image.rgba,
            image.width,
            image.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
    click(app.world_mut(), Action::ToggleSource);
    app.world_mut().insert_resource(Viewport::new(1200., 850.));
    for _ in 0..4 {
        rndr_paint::frame(&mut app);
    }
    let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
        exporter
            .render_frame(Some(world), frame, 1200, 850, 1.)
            .unwrap()
    });
    image::save_buffer(
        "verification/native-notes-polish-source.png",
        &image.rgba,
        image.width,
        image.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

#[test]
fn integrated_note_band_preserves_documents_across_surface_switches() {
    let mut app = crate::ui::app();
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    load(app.world_mut(), "a.md", "# Alpha", Some("v1"));
    load(app.world_mut(), "b.md", "# Beta", Some("v2"));
    let document = app.world().resource::<Notes>().unwrap().views["b.md"].document;
    for width in [1200., 760., 1600.] {
        app.world_mut().insert_resource(Viewport::new(width, 850.));
        for _ in 0..8 {
            app.update();
        }
        let w = app.world();
        let n = w.resource::<Notes>().unwrap();
        let tabs = n.tabstrip.unwrap();
        assert!(w.has::<Hidden>(tabs));
        let tab = w
            .query::<Tab>()
            .iter()
            .find(|(_, t)| t.id == n.views["b.md"].tab)
            .unwrap()
            .0;
        let r = w.get::<Rect>(tab).unwrap();
        assert!(r.y >= 0. && r.y + r.h <= crate::ui::chrome::HEIGHT);
        let toolbar = w.get::<Rect>(n.toolbar.unwrap()).unwrap();
        assert!(toolbar.y >= crate::ui::chrome::HEIGHT);
        for child in children_of(w, n.toolbar.unwrap()) {
            let r = w.get::<Rect>(child).unwrap();
            assert!(r.x + r.w <= width + 1., "note action clipped: {r:?}");
        }
    }
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Chat);
    for _ in 0..3 {
        app.update();
    }
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    for _ in 0..3 {
        app.update();
    }
    assert_eq!(
        app.world().resource::<Notes>().unwrap().views["b.md"].document,
        document
    );
}

#[test]
fn native_note_tabs_activate_only_their_own_retained_document() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "# Alpha", Some("v1"));
    load(w, "b.md", "# Beta", Some("v2"));
    let n = w.resource::<Notes>().unwrap();
    let (strip, tab, preview) = (
        n.tabstrip.unwrap(),
        n.views["a.md"].tab,
        n.views["a.md"].preview,
    );
    send(
        w,
        TabStripEvent {
            strip,
            kind: TabStripEventKind::Activated(TabId(tab)),
        },
    );
    app.add_system(Schedule::Update, tick);
    app.update();
    let w = app.world_mut();
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("a.md")
    );
    assert!(!w.has::<Hidden>(preview));
    assert!(drain_commands(w).is_empty());
}

#[test]
fn revision_capture_tracks_edits_reverts_and_remote_reload() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("v1"));
    tick(w);
    let document = w.resource::<Notes>().unwrap().views["a.md"].document;
    let revision = w
        .resource::<SourceDocuments>()
        .unwrap()
        .get(document)
        .unwrap()
        .revision();
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"].captured_revision,
        Some(revision)
    );
    for _ in 0..4 {
        tick(w);
    }
    edit(w, "a.md", "draft");
    assert!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .dirty
    );
    edit(w, "a.md", "alpha");
    assert!(
        !w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .dirty
    );
    click(w, Action::Check);
    let command = drain_commands(w).pop().unwrap();
    apply(
        w,
        NoteUpdate {
            command,
            result: Ok(Response::Loaded(response("a.md", "remote", Some("v2")))),
        },
    );
    tick(w);
    assert_eq!(
        w.resource::<SourceDocuments>()
            .unwrap()
            .get(document)
            .unwrap()
            .text(),
        "remote"
    );
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        "remote"
    );
}

#[test]
fn find_retains_per_note_query_and_source_identity_across_modes() {
    let mut app = fixture();
    let w = app.world_mut();
    load(
        w,
        "a.md",
        "---\ntitle: Exact\n---\n🦀 alpha alpha",
        Some("a1"),
    );
    click(w, Action::Write);
    let document = w.resource::<Notes>().unwrap().views["a.md"].document;
    click(w, Action::Find);
    let n = w.resource::<Notes>().unwrap();
    assert!(n.source && !n.live);
    let bar = n.views["a.md"].find.unwrap();
    w.get_mut::<Label>(bar.query).unwrap().text = "alpha".into();
    rndr_ui::source_tools::apply_find_bars(w);
    assert_eq!(w.get::<Label>(bar.status).unwrap().text, "2 matches");
    assert_eq!(w.resource::<Focus>().unwrap().entity, Some(bar.query));
    load(w, "b.md", "beta", Some("b1"));
    assert!(w.has::<Hidden>(bar.root));
    click(w, Action::Open("a.md".into()));
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"].document,
        document
    );
    assert_eq!(
        w.resource::<Notes>().unwrap().views["a.md"]
            .find
            .unwrap()
            .root,
        bar.root
    );
    assert!(!w.has::<Hidden>(bar.root));
    click(w, Action::Read);
    assert!(w.has::<Hidden>(bar.root));
    click(w, Action::Find);
    assert!(!w.has::<Hidden>(bar.root));
    assert_eq!(w.get::<Label>(bar.query).unwrap().text, "alpha");
    click(w, Action::Find);
    assert!(w.has::<Hidden>(bar.root));
    assert!(drain_commands(w).is_empty());
}

#[test]
fn find_replace_uses_shared_commands_preserving_metadata_and_undo() {
    let mut app = fixture();
    let w = app.world_mut();
    let original = "\u{feff}---\r\ntitle: Exact\r\n---\r\n🦀 alpha alpha\n";
    load(w, "a.md", original, Some("a1"));
    click(w, Action::Find);
    let n = w.resource::<Notes>().unwrap();
    let bar = n.views["a.md"].find.unwrap();
    let document = n.views["a.md"].document;
    w.get_mut::<Label>(bar.query).unwrap().text = "alpha".into();
    w.get_mut::<Label>(bar.replacement).unwrap().text = "β".into();
    rndr_ui::source_tools::apply_find_bars(w);
    // Activate the real shared button rather than bypassing its dispatcher.
    let replace = w
        .entities_with::<Semantics>()
        .into_iter()
        .find(|e| w.get::<Semantics>(*e).and_then(|s| s.name.as_deref()) == Some("Replace all"))
        .unwrap();
    assert_eq!(try_activate(w, replace), ActivationResult::Accepted);
    rndr_ui::source_tools::apply_find_bars(w);
    tick(w);
    let n = w.resource::<Notes>().unwrap();
    assert_eq!(
        n.core.get("a.md").unwrap().content,
        original.replace("alpha", "β")
    );
    assert!(n.core.get("a.md").unwrap().dirty);
    assert_eq!(
        n.core.get("a.md").unwrap().content_hash.as_deref(),
        Some("a1")
    );
    w.resource_mut::<SourceDocuments>()
        .unwrap()
        .get_mut(document)
        .unwrap()
        .undo()
        .unwrap();
    tick(w);
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("a.md")
            .unwrap()
            .content,
        original
    );
    assert!(drain_commands(w).is_empty());
}

#[test]
fn find_cannot_hide_active_rich_composition() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "alpha", Some("a1"));
    click(w, Action::Write);
    let id = w.resource::<Notes>().unwrap().views["a.md"].rich_document;
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .composition_start(0, 0)
        .unwrap();
    click(w, Action::Find);
    let n = w.resource::<Notes>().unwrap();
    assert!(n.live && !n.source);
    assert!(n.views["a.md"].find.is_none());
    assert!(drain_commands(w).is_empty());
}

fn summary(path: &str, title: &str, date: &str) -> VaultNoteSummary {
    serde_json::from_value(json!({"path":path,"title":title,"modified_at_utc":date})).unwrap()
}

#[test]
fn default_sidebar_lists_loaded_notes_by_date_without_opening_folders() {
    let mut app = fixture();
    let w = app.world_mut();
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    assert_eq!(n.browse, Browse::Recent);
    assert!(w.get::<Hidden>(n.search.unwrap()).is_some());
    n.list = vec![
        summary("a/archive.md", "Archived", "2021-03-04T00:00:00Z"),
        summary("b/design.md", "Design", "2022-04-02T00:00:00Z"),
    ];
    n.list[1].kind = "Project".into();
    let (nodes, _) = library_model(&mut n);
    assert!(nodes.iter().all(|node| node.parent.is_none()));
    assert_eq!(nodes[0].label, "Design");
    assert_eq!(nodes[0].secondary, "Apr 2 · Project");
    assert_eq!(nodes[1].secondary, "Mar 4 · Note");
}

#[test]
fn recent_browse_matches_visit_then_modified_contract_without_duplicate_paths() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "folder/old.md", "draft", Some("v1"));
    edit(w, "folder/old.md", "retained draft");
    let source = w.resource::<Notes>().unwrap().views["folder/old.md"].document;
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    n.list = vec![
        summary("folder/old.md", "Same title", "2020-01-01T00:00:00Z"),
        summary("new.md", "Same title", "2026-01-01T00:00:00Z"),
        summary("middle.md", "Middle", "2025-01-01T00:00:00Z"),
        summary("new.md", "Duplicate page", "2026-01-01T00:00:00Z"),
    ];
    n.redraw = true;
    w.insert_resource(n);
    tick(w);
    click(w, Action::Browse(Browse::Recent));
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    let (nodes, expanded) = library_model(&mut n);
    assert!(expanded.is_empty());
    assert_eq!(
        nodes
            .iter()
            .map(|v| n.tree_paths[&v.id].as_str())
            .collect::<Vec<_>>(),
        vec!["folder/old.md", "new.md", "middle.md"]
    );
    assert!(nodes.iter().all(|v| v.parent.is_none()));
    assert_eq!(
        n.core.get("folder/old.md").unwrap().content,
        "retained draft"
    );
    assert_eq!(n.views["folder/old.md"].document, source);
    w.get_mut::<Label>(n.search.unwrap()).unwrap().text = "same TITLE".into();
    n.filter = "same TITLE".into();
    assert_eq!(library_model(&mut n).0.len(), 2);
    w.insert_resource(n);
    click(w, Action::Browse(Browse::Folders));
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    assert_eq!(n.filter, "same TITLE");
    assert_eq!(library_model(&mut n).0.len(), 3);
    w.insert_resource(n);
    assert!(drain_commands(w).is_empty());
}

#[test]
fn selected_then_activated_tree_event_queues_one_load_and_ignores_foreign_tree() {
    let mut app = fixture();
    let w = app.world_mut();
    let mut n = std::mem::take(w.resource_mut::<Notes>().unwrap());
    n.list = vec![
        summary("a.md", "Same", "2026-01-01T00:00:00Z"),
        summary("b.md", "Same", "2026-01-01T00:00:00Z"),
    ];
    n.redraw = true;
    w.insert_resource(n);
    tick(w);
    let n = w.resource::<Notes>().unwrap();
    let tree = n.tree.unwrap().root;
    let a = n.tree_ids["note:a.md"];
    let b = n.tree_ids["note:b.md"];
    assert_ne!(a, b);
    send(
        w,
        TreeEvent {
            tree,
            kind: TreeEventKind::Selected(Some(a)),
        },
    );
    send(
        w,
        TreeEvent {
            tree,
            kind: TreeEventKind::Activated(a),
        },
    );
    let foreign = w.spawn((Layout::row(),));
    send(
        w,
        TreeEvent {
            tree: foreign,
            kind: TreeEventKind::Activated(b),
        },
    );
    app.update();
    let w = app.world_mut();
    tick(w);
    let commands = drain_commands(w);
    assert_eq!(commands.len(), 1);
    assert!(matches!(&commands[0].operation, Operation::Load(p) if p == "a.md"));
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("a.md")
    );
}

#[test]
fn tabs_reorder_without_recreating_history_or_changing_selection() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "z.md", "z", Some("z1"));
    load(w, "a.md", "a", Some("a1"));
    edit(w, "z.md", "draft z");
    let n = w.resource::<Notes>().unwrap();
    assert_eq!(n.tab_order, vec!["z.md", "a.md"]);
    let a = TabId(n.views["a.md"].tab);
    let z = TabId(n.views["z.md"].tab);
    let source = n.views["z.md"].document;
    let strip = n.tabstrip.unwrap();
    send(
        w,
        TabStripEvent {
            strip,
            kind: TabStripEventKind::Reordered(rndr_ui::tabs::TabMove {
                id: a,
                target: z,
                place: rndr_ui::drag::DropPlace::Before,
            }),
        },
    );
    app.update();
    let w = app.world_mut();
    tick(w);
    let n = w.resource::<Notes>().unwrap();
    assert_eq!(n.tab_order, vec!["a.md", "z.md"]);
    assert_eq!(n.selected.as_deref(), Some("a.md"));
    assert_eq!(n.views["z.md"].document, source);
    assert_eq!(n.core.get("z.md").unwrap().content, "draft z");
    assert!(drain_commands(w).is_empty());
}

#[test]
#[ignore = "Synthetic 12-case native render fixture; coordinator build lane and pixel comparison required"]
fn notes_modes_appearances_widths_render_fixture() {
    use std::sync::Arc;
    let mut app = crate::ui::app();
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    // Activation requires a root-identity reply before it admits note loads.
    // Exercise that real handshake rather than misrouting Loaded to Identity.
    let identity = drain_commands(app.world_mut()).pop().unwrap();
    assert!(matches!(
        identity.operation,
        Operation::Manage(management::Command::Identity)
    ));
    apply(
        app.world_mut(),
        NoteUpdate {
            command: identity,
            result: Ok(Response::Managed(
                json!({"activeRootId":"fixture-root","roots":[]}),
            )),
        },
    );
    let listing = drain_commands(app.world_mut());
    assert_eq!(listing.len(), 1);
    assert!(matches!(listing[0].operation, Operation::List { .. }));
    apply(
        app.world_mut(),
        NoteUpdate {
            command: listing.into_iter().next().unwrap(),
            result: Ok(Response::List(VaultNotesListResponse {
                notes: vec![summary(
                    "fixtures/synthetic.md",
                    "Synthetic parity fixture",
                    "2026-01-01T00:00:00Z",
                )],
                vault_generation: Some(1),
                next_cursor: None,
                truncated: false,
                reset_required: false,
            })),
        },
    );
    let engine: Arc<dyn TextEngine> = Arc::new(rndr_render::ParleyText::new());
    app.world_mut().insert_resource(engine);
    // Intentionally synthetic: no daemon IO, live note writes or real secrets.
    let source = "\u{feff}---\r\ntitle: Synthetic parity fixture\r\ntags: [fixture, review]\r\n---\r\n# Synthetic Notes\n\nUnicode: café 🦀 中文. **Bold**, *italic*, `code` and [link](https://example.com).\n\n## Checklist\n\n- [ ] Preserve draft\n- [x] Preserve source\n\n> A quote with a long line to exercise wrapping and narrow layouts.\n\n```rust\nfn fixture() { println!(\"synthetic\"); }\n```\n\n| Kind | State |\n| --- | --- |\n| Mixed blocks | Retained |\n\n### Ending\n\nFinal paragraph.\n";
    load(
        app.world_mut(),
        "fixtures/synthetic.md",
        source,
        Some("fixture-v1"),
    );
    app.world_mut().resource_mut::<Notes>().unwrap().list = vec![summary(
        "fixtures/synthetic.md",
        "Synthetic parity fixture",
        "2026-01-01T00:00:00Z",
    )];
    app.world_mut().resource_mut::<Notes>().unwrap().redraw = true;
    tick(app.world_mut());
    let mut exporter = rndr_render::Exporter::new().unwrap();
    std::fs::create_dir_all("verification").unwrap();
    for dark in [true, false] {
        for (width, height, size) in [(1440, 900, "wide"), (900, 850, "narrow")] {
            for mode in ["read", "source", "rich"] {
                publish_system_appearance(
                    app.world_mut(),
                    SystemAppearance {
                        dark: Some(dark),
                        ..Default::default()
                    },
                );
                click(app.world_mut(), Action::Read);
                match mode {
                    "source" => click(app.world_mut(), Action::ToggleSource),
                    "rich" => click(app.world_mut(), Action::Write),
                    _ => {}
                }
                app.world_mut()
                    .insert_resource(Viewport::new(width as f32, height as f32));
                for _ in 0..4 {
                    rndr_paint::frame(&mut app);
                }
                let (_, image) = rndr_paint::frame_with_snapshot_frame(&mut app, |world, frame| {
                    exporter
                        .render_frame(Some(world), frame, width, height, 1.)
                        .unwrap()
                });
                image::save_buffer(
                    format!(
                        "verification/native-notes-fixture-{mode}-{}-{size}.png",
                        if dark { "dark" } else { "light" }
                    ),
                    &image.rgba,
                    image.width,
                    image.height,
                    image::ColorType::Rgba8,
                )
                .unwrap();
                assert_eq!(
                    app.world()
                        .resource::<Notes>()
                        .unwrap()
                        .core
                        .get("fixtures/synthetic.md")
                        .unwrap()
                        .content,
                    source
                );
            }
        }
    }
}

#[test]
fn find_shortcut_routes_only_owned_loaded_documents_and_rejects_composition() {
    let mut app = fixture();
    let w = app.world_mut();
    assert!(!shortcut(w, "find"));
    load(w, "a.md", "alpha", Some("a1"));
    assert!(!shortcut(w, "unknown"));
    assert!(shortcut(w, "find"));
    assert!(w.resource::<Notes>().unwrap().views["a.md"].find_open);
    click(w, Action::Write);
    let id = w.resource::<Notes>().unwrap().views["a.md"].rich_document;
    w.resource_mut::<MarkdownDocuments>()
        .unwrap()
        .get_mut(id)
        .unwrap()
        .composition_start(0, 0)
        .unwrap();
    assert!(!shortcut(w, "find"));
    assert!(w.resource::<Notes>().unwrap().live);
    assert!(drain_commands(w).is_empty());
}

#[test]
fn group_popup_keeps_library_in_place_and_search_preserves_scope() {
    let mut app = fixture();
    app.update();
    let w = app.world_mut();
    let n = w.resource::<Notes>().unwrap();
    let tree = n.tree.unwrap().root;
    let trigger = n
        .actions
        .values()
        .find(|a| matches!(a, Action::Picker(Picker::Group, _)))
        .unwrap()
        .clone();
    click(w, trigger);
    let n = w.resource::<Notes>().unwrap();
    assert_eq!(n.tree.unwrap().root, tree);
    let (menu, items) = n.menu.as_ref().unwrap();
    let id = *items
        .iter()
        .find(|(_, a)| matches!(a, Action::Group(Some("projects/"))))
        .unwrap()
        .0;
    let picked = rndr_ui::menu::MenuPicked {
        menu: menu.root,
        item: id,
    };
    send(w, picked);
    app.update();
    let w = app.world_mut();
    tick(w);
    assert_eq!(w.resource::<Notes>().unwrap().group, Some("projects/"));
    click(w, Action::SearchList);
    let n = w.resource::<Notes>().unwrap();
    assert_eq!(w.resource::<Focus>().unwrap().entity, n.search);
    assert!(w.has::<Hidden>(n.header.unwrap()));
    click(w, Action::SearchList);
    assert_eq!(w.resource::<Notes>().unwrap().group, Some("projects/"));
    assert!(drain_commands(w).is_empty());
}

fn names(w: &World, parent: Entity) -> Vec<String> {
    children_of(w, parent)
        .into_iter()
        .filter_map(|e| w.get::<Semantics>(e).and_then(|s| s.name.clone()))
        .collect()
}

#[test]
fn note_header_is_one_quiet_row_and_the_rest_lives_behind_more() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "# A\n\nbody", Some("v1"));
    tick(w);
    let toolbar = w.resource::<Notes>().unwrap().toolbar.unwrap();
    // A clean note: the path, find and "…", no Save and no mode buttons.
    assert_eq!(names(w, toolbar), ["Find / Replace", "More note actions"]);
    edit(w, "a.md", "# A\n\nbody, edited");
    assert!(names(w, toolbar).contains(&"Save".to_string()));
    // Writing shows four format glyphs, not seven text buttons.
    click(w, Action::Write);
    tick(w);
    let formatting = w.resource::<Notes>().unwrap().formatting.unwrap();
    assert_eq!(names(w, formatting), ["Bold", "Italic", "Heading", "List"]);
    // "…" opens a menu whose picks route through the same actions.
    let more = children_of(w, toolbar)
        .into_iter()
        .find(|e| {
            w.get::<Semantics>(*e).and_then(|s| s.name.as_deref()) == Some("More note actions")
        })
        .unwrap();
    let id = w
        .resource::<Notes>()
        .unwrap()
        .actions
        .iter()
        .find(|(_, a)| matches!(a, Action::Overflow(anchor) if *anchor == more))
        .map(|(id, _)| *id)
        .expect("the … button routes to the overflow menu");
    assert!(action(w, &HostIntent::Command(id)));
    let (menu, actions) = w.resource::<Notes>().unwrap().menu.clone().unwrap();
    let source = actions
        .iter()
        .find(|(_, a)| matches!(a, Action::ToggleSource))
        .map(|(id, _)| *id)
        .unwrap();
    assert!(
        actions
            .values()
            .any(|a| matches!(a, Action::Format(MarkdownCommand::Quote)))
    );
    let before = w.resource::<Notes>().unwrap().source;
    send(
        w,
        rndr_ui::menu::MenuPicked {
            menu: menu.root,
            item: source,
        },
    );
    app.update();
    tick(app.world_mut());
    assert_ne!(app.world().resource::<Notes>().unwrap().source, before);
}
#[test]
fn closing_a_clean_note_releases_its_source_and_rich_documents() {
    let mut app = fixture();
    let w = app.world_mut();
    load(
        w,
        "a.md",
        &"# Long note\n\nBody text.\n".repeat(500),
        Some("v1"),
    );
    let (document, rich) = {
        let v = &w.resource::<Notes>().unwrap().views["a.md"];
        (v.document, v.rich_document)
    };
    assert!(
        w.resource::<SourceDocuments>()
            .unwrap()
            .get(document)
            .is_some()
    );
    let open = w.resource::<Notes>().unwrap().selected.clone().unwrap();
    click(w, Action::Manage(management::Action::CloseNote(open)));
    assert!(!w.resource::<Notes>().unwrap().views.contains_key("a.md"));
    assert!(
        w.resource::<SourceDocuments>()
            .unwrap()
            .get(document)
            .is_none()
    );
    assert!(
        w.resource::<MarkdownDocuments>()
            .unwrap()
            .get(rich)
            .is_none()
    );
}

#[test]
fn navigation_context_tracks_emitting_preview_and_preserves_parked_dirty_note() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "folder/a.md", "one", Some("v1"));
    let preview = w.resource::<Notes>().unwrap().views["folder/a.md"].preview;
    edit(w, "folder/a.md", "unsaved draft");
    load(w, "other.md", "two", Some("v2"));
    assert_eq!(link_context(w, preview).as_deref(), Some("folder/a.md"));
    assert!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("folder/a.md")
            .unwrap()
            .dirty
    );
    assert_eq!(
        w.resource::<Notes>()
            .unwrap()
            .core
            .get("folder/a.md")
            .unwrap()
            .content,
        "unsaved draft"
    );
    assert!(!can_rebind(w));
}

#[test]
fn navigation_waits_for_confirmed_identity_and_failure_drops_deferred_open() {
    let mut app = fixture();
    let w = app.world_mut();
    activate(w);
    w.resource_mut::<Notes>().unwrap().pending_navigation = Some("target.md".into());
    let command = drain_commands(w)
        .into_iter()
        .find(|c| {
            matches!(
                c.operation,
                Operation::Manage(management::Command::Identity)
            )
        })
        .unwrap();
    apply(
        w,
        NoteUpdate {
            command,
            result: Err("offline".into()),
        },
    );
    let n = w.resource::<Notes>().unwrap();
    assert!(n.selected.is_none());
    assert!(n.pending_navigation.is_none());
    assert!(!n.initializing);
    assert!(drain_commands(w).is_empty());
}

#[test]
fn a_titled_note_waits_for_the_vault_then_is_created_once() {
    for known in [true, false] {
        let mut app = crate::ui::app();
        app.update();
        let w = app.world_mut();
        create_titled(w, "Plans/Launch");
        tick(w);
        let mut asked = drain_commands(w);
        assert_eq!(asked.len(), 1, "only the vault's identity");
        let roots = serde_json::json!({"activeRootId": "vault", "roots": []});
        let result = if known {
            Ok(Response::Managed(roots))
        } else {
            Err("offline".into())
        };
        let command = asked.remove(0);
        apply(w, NoteUpdate { command, result });
        tick(w);
        let created = drain_commands(w)
            .into_iter()
            .filter(|c| {
                matches!(&c.operation, Operation::Manage(management::Command::Create(p)) if p == "Plans/Launch.md")
            })
            .count();
        assert_eq!(created, usize::from(known));
    }
}

#[test]
fn navigation_heading_scrolls_to_offscreen_duplicate_in_preview() {
    let mut app = fixture();
    let body = format!(
        "# Topic\n\n{}\n\n# Topic\n\nEnd",
        (0..100)
            .map(|i| format!("Paragraph {i}.\n\n"))
            .collect::<String>()
    );
    load(app.world_mut(), "long.md", &body, Some("v1"));
    let preview = {
        let n = app.world_mut().resource_mut::<Notes>().unwrap();
        n.live = false;
        n.source = false;
        n.pending_heading = Some(("long.md".into(), "topic-1".into()));
        n.redraw = true;
        n.views["long.md"].preview
    };
    for _ in 0..4 {
        tick(app.world_mut());
        app.update();
    }
    assert!(
        app.world()
            .resource::<Notes>()
            .unwrap()
            .pending_heading
            .is_none()
    );
    assert!(app.world().get::<Scroll>(preview).unwrap().offset[1] < -100.);
    assert_eq!(
        app.world()
            .resource::<Notes>()
            .unwrap()
            .core
            .get("long.md")
            .unwrap()
            .content,
        body
    );
}

#[test]
fn workspace_reparents_complete_note_without_losing_draft_or_document() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "a.md", "saved", Some("v1"));
    edit(w, "a.md", "unsaved draft");
    load(w, "b.md", "other", Some("v2"));
    let items = workspace_items(w);
    let item = items.iter().find(|i| i.path == "a.md").unwrap();
    assert!(item.dirty);
    let entity = item.entity;
    let view = &w.resource::<Notes>().unwrap().views["a.md"];
    let document = view.document;
    let source = view.handle.root;
    let rich = view.rich.root;
    let preview = view.preview;
    assert!(children_of(w, entity).contains(&source));
    assert!(children_of(w, entity).contains(&rich));
    assert!(children_of(w, entity).contains(&preview));
    let home = w.resource::<Notes>().unwrap().editors.unwrap();
    let workspace = w.spawn((Layout::column(),));
    set_parent(w, entity, workspace);
    workspace_show(w, &["a.md".into(), "b.md".into()]);
    tick(w);
    assert!(!w.has::<Hidden>(entity));
    assert!(workspace_focus(w, "a.md"));
    assert!(!workspace_focus(w, "missing.md"));
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("a.md")
    );
    workspace_show(w, &[]);
    set_parent(w, entity, home);
    tick(w);
    let n = w.resource::<Notes>().unwrap();
    assert_eq!(n.views["a.md"].root, entity);
    assert_eq!(n.views["a.md"].document, document);
    assert_eq!(n.core.get("a.md").unwrap().content, "unsaved draft");
    assert!(n.core.get("a.md").unwrap().dirty);
}

#[test]
#[ignore = "Notes landing with recent notes, Parley/GPU offscreen"]
fn notes_landing_visual_acceptance() {
    let mut app = crate::ui::app();
    app.world_mut().insert_resource(Viewport::new(1200., 800.));
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    let w = app.world_mut();
    let now = chrono::Utc::now();
    w.resource_mut::<Notes>().unwrap().list = [
        ("Medousa backlog — Encrypted secret sharing", 0),
        ("Workspace redesign notes", 0),
        ("What Makes a Great Code Editor", 1),
        ("Chinese Elm — Indoor Bonsai Care Guide", 4),
        ("Fleet recovery and retry repair", 9),
    ]
    .iter()
    .enumerate()
    .map(|(i, (title, days))| {
        let mut note = response(&format!("Backlog/note-{i}.md"), "", Some("v1")).note;
        note.title = (*title).into();
        let mut v = serde_json::from_value::<VaultNoteSummary>(serde_json::to_value(note).unwrap())
            .unwrap();
        v.modified_at_utc = now - chrono::Duration::days(*days);
        v
    })
    .collect();
    w.resource_mut::<Notes>().unwrap().redraw = true;
    crate::ui::visual_tests::render_dark(&mut app, "native-landing-notes");
}

fn menu_scene() -> App {
    let mut app = crate::ui::app();
    app.world_mut().insert_resource(Viewport::new(1200., 800.));
    app.update();
    crate::surfaces::select(app.world_mut(), crate::surfaces::SurfaceId::Notes);
    let w = app.world_mut();
    let n = w.resource_mut::<Notes>().unwrap();
    n.core = VaultBufferCore::new("vault-a");
    n.list_pending = None;
    n.management.pending = None;
    n.list = vec![
        summary("ideas/one.md", "One", "2026-01-03T00:00:00Z"),
        summary("ideas/two.md", "Two", "2026-01-02T00:00:00Z"),
        summary("three.md", "Three", "2026-01-01T00:00:00Z"),
    ];
    n.redraw = true;
    drain_commands(w);
    load(w, "three.md", "saved", Some("v1"));
    for _ in 0..4 {
        app.update();
    }
    drain_commands(app.world_mut());
    app
}
fn tree_row(w: &World, key: &str) -> [f32; 2] {
    let n = w.resource::<Notes>().unwrap();
    let row = n.tree.unwrap().row(w, n.tree_ids[key]).unwrap();
    crate::menus::tests::middle(w, row)
}

#[test]
fn right_clicking_a_note_offers_its_menu_without_opening_it() {
    use crate::menus::tests::{labels, pick, right_click};
    let mut app = menu_scene();
    let at = tree_row(app.world(), "note:ideas/two.md");
    right_click(&mut app, at);
    assert_eq!(
        labels(app.world()),
        [
            "Open",
            "Copy path",
            "New note here…",
            "Rename or move…",
            "Move to trash…"
        ]
    );
    let selected = |app: &App| app.world().resource::<Notes>().unwrap().selected.clone();
    assert_eq!(selected(&app).as_deref(), Some("three.md"));
    assert!(app.world().resource::<Notes>().unwrap().loads.is_empty());

    // Renaming starts from the note's own path and leaves the open one alone.
    pick(&mut app, "Rename or move…");
    let input = app.world().resource::<Notes>().unwrap().management.input;
    let input = input.unwrap();
    let text = &app.world().get::<Label>(input).unwrap().text;
    assert_eq!(text, "ideas/two.md");
    assert_eq!(app.world().resource::<Focus>().unwrap().entity, Some(input));
    let w = app.world_mut();
    w.get_mut::<Label>(input).unwrap().text = "ideas/second.md".into();
    let submit = management::Action::SubmitMove("ideas/two.md".into());
    click(w, Action::Manage(submit));
    let moved = drain_commands(w).pop().unwrap();
    let mut done = write("ideas/second.md", Some("x"), Some("v2"));
    done.created = false;
    apply(
        w,
        NoteUpdate {
            command: moved,
            result: Ok(Response::Managed(serde_json::to_value(done).unwrap())),
        },
    );
    assert_eq!(selected(&app).as_deref(), Some("three.md"));
}

#[test]
fn trashing_from_the_list_asks_first_and_drafts_are_kept() {
    use crate::menus::tests::{labels, pick, right_click};
    let mut app = menu_scene();
    let at = tree_row(app.world(), "note:ideas/one.md");
    right_click(&mut app, at);
    pick(&mut app, "Move to trash…");
    let deleting = |app: &App| {
        let n = app.world().resource::<Notes>().unwrap();
        n.management.pending.is_some()
    };
    assert!(!deleting(&app));
    pick(&mut app, "Move to trash");
    assert!(deleting(&app));

    let mut app = menu_scene();
    edit(app.world_mut(), "three.md", "unsaved");
    app.update();
    let at = tree_row(app.world(), "note:three.md");
    right_click(&mut app, at);
    pick(&mut app, "Move to trash…");
    assert!(labels(app.world()).len() > 2, "a draft is never trashed");
}

#[test]
fn a_folder_starts_new_notes_inside_it() {
    use crate::menus::tests::{pick, right_click};
    let mut app = menu_scene();
    click(app.world_mut(), Action::Browse(Browse::Folders));
    for _ in 0..3 {
        app.update();
    }
    let at = tree_row(app.world(), "folder:ideas");
    right_click(&mut app, at);
    pick(&mut app, "New note here…");
    let n = app.world().resource::<Notes>().unwrap();
    let input = n.management.input.unwrap();
    assert_eq!(app.world().get::<Label>(input).unwrap().text, "ideas/");
}

#[test]
#[ignore = "writes local visual acceptance PNGs"]
fn notes_menus_visual_acceptance() {
    use crate::menus::tests::{pick, right_click};
    let mut app = menu_scene();
    crate::ui::visual_tests::render_dark(&mut app, "notes-menu-none");
    let at = tree_row(app.world(), "note:ideas/two.md");
    right_click(&mut app, at);
    std::thread::sleep(std::time::Duration::from_millis(400));
    crate::ui::visual_tests::render_dark(&mut app, "notes-menu-row");
    pick(&mut app, "Rename or move…");
    crate::ui::visual_tests::render_dark(&mut app, "notes-menu-rename");
}

#[test]
fn writing_a_note_has_the_text_menu() {
    use crate::menus::tests::{middle, pick, right_click};
    let mut app = menu_scene();
    click(app.world_mut(), Action::Write);
    for _ in 0..3 {
        app.update();
    }
    let rich = app.world().resource::<Notes>().unwrap().views["three.md"]
        .rich
        .root;
    let at = middle(app.world(), rich);
    right_click(&mut app, at);
    pick(&mut app, "Select all");
    app.update();
    right_click(&mut app, at);
    pick(&mut app, "Copy");
    app.update();
    let copied = &app.world().resource::<Clipboard>().unwrap().text;
    assert_eq!(copied.trim(), "saved");
}

mod workshops_notes {
    use super::*;
    use crate::{auxiliary, workshops};
    type Rx = tokio::sync::mpsc::UnboundedReceiver<auxiliary::Command>;
    struct Fixture {
        app: App,
        dir: tempfile::TempDir,
        _chat: Vec<tokio::sync::mpsc::UnboundedReceiver<crate::backend::Request>>,
        a: Rx,
        b: Rx,
    }
    fn command(rx: &mut Rx) -> NoteCommand {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            match rx.try_recv() {
                Ok(auxiliary::Command::Note(c)) => return c,
                Ok(_) => continue,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
                    if std::time::Instant::now() < until =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(1))
                }
                Err(e) => panic!("Expected Notes command: {e}"),
            }
        }
    }
    fn vault(owner: &str, root: &str) -> Vault {
        Vault {
            owner: owner.into(),
            root: root.into(),
        }
    }
    fn catalog(roots: &[(&str, &str, &str)]) -> sources::Catalog {
        let info = roots.iter().enumerate().map(|(i, (id, _, _))| json!({"id":id,"label":id,"path":format!("/vault/{id}"),"isDefault":i==0,"active":i==0})).collect::<Vec<_>>();
        sources::Catalog {
            roots: serde_json::from_value(json!({"activeRootId": roots[0].0,"roots":info}))
                .unwrap(),
            notes: roots
                .iter()
                .map(|(id, title, date)| {
                    (id.to_string(), vec![summary("folder/same.md", title, date)])
                })
                .collect(),
            errors: HashMap::new(),
        }
    }
    fn reply(w: &mut World, c: NoteCommand, result: Response) {
        apply(
            w,
            NoteUpdate {
                command: c,
                result: Ok(result),
            },
        );
    }
    impl Fixture {
        fn unloaded() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut app = crate::ui::app();
            let w = app.world_mut();
            let _chat = workshops::install_fixture(
                w,
                dir.path().join("sources.json"),
                &[("a", "Studio"), ("b", "Laptop"), ("c", "Field kit")],
            );
            let a = workshops::attach_browse_fixture(w, "a", 11);
            let b = workshops::attach_browse_fixture(w, "b", 22);
            w.insert_resource(Viewport::new(1200., 850.));
            app.update();
            Self {
                app,
                dir,
                _chat,
                a,
                b,
            }
        }
        fn new() -> Self {
            let mut f = Self::unloaded();
            let w = f.app.world_mut();
            crate::surfaces::select(w, crate::surfaces::SurfaceId::Notes);
            auxiliary::dispatch(w);
            reply(
                w,
                command(&mut f.a),
                Response::Catalog(catalog(&[
                    ("Personal", "Studio notes", "2026-11-01T00:00:00Z"),
                    ("Archive", "Archive notes", "2026-11-02T00:00:00Z"),
                ])),
            );
            reply(
                w,
                command(&mut f.b),
                Response::Catalog(catalog(&[(
                    "Personal",
                    "Laptop notes",
                    "2026-11-03T00:00:00Z",
                )])),
            );
            f
        }
    }
    const DATE: &str = "2026-11-01T00:00:00Z";

    fn chat_view(w: &mut World, owner: &str) -> Entity {
        let session = crate::routing::qualify(owner, "link-fixture");
        let chat = &mut w.resource_mut::<crate::ui::Model>().unwrap().chat;
        chat.hydrate(session.clone(), owner.into(), vec![], None)
            .unwrap();
        chat.status = "Original chat status".into();
        let parent = w.spawn((Layout::column(),));
        let root = crate::timeline::setup(w, parent);
        let snapshot = serde_json::from_value(json!({
            "sessionId": session, "authorityId": owner, "revision": 1, "items": []
        }))
        .unwrap();
        crate::timeline::sync(w, root, Some(&snapshot));
        let view = w.spawn((Layout::column(),));
        set_parent(w, view, root);
        view
    }

    #[test]
    fn navigation_rich_editor_link_event_opens_relative_note_without_losing_draft() {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        let v = vault("a", "Personal");
        let first = v.key("folder/current.md");
        click(w, Action::Open(first.clone()));
        auxiliary::dispatch(w);
        reply(
            w,
            command(&mut f.a),
            Response::Loaded(response("folder/current.md", "[Next](Next.md)", Some("v1"))),
        );
        edit(w, &first, "[Next](Next.md) unsaved");
        let rich = w.resource::<Notes>().unwrap().views[&first].rich.root;
        assert_eq!(link_context(w, rich).as_deref(), Some(first.as_str()));
        send(
            w,
            LinkActivated {
                view: rich,
                href: "Next.md".into(),
            },
        );
        f.app.update();
        let w = f.app.world_mut();
        let roots = command(&mut f.a);
        assert!(matches!(roots.operation, Operation::LinkRoots));
        assert_eq!(roots.target(), Some(("a", Some(11))));
        assert_eq!(selected_path(w).as_ref(), Some(&first));
        reply(
            w,
            roots,
            Response::LinkRoots(
                catalog(&[
                    ("Personal", "Emitting vault", DATE),
                    ("Archive", "Other vault", DATE),
                ])
                .roots,
            ),
        );
        let n = w.resource::<Notes>().unwrap();
        assert_eq!(n.selected, Some(v.key("folder/Next.md")));
        let draft = n.core.get(&first).unwrap();
        assert!(draft.dirty);
        assert_eq!(draft.content, "[Next](Next.md) unsaved");
    }

    #[test]
    fn first_chat_link_waits_for_emitter_roots_and_keeps_heading() {
        let mut f = Fixture::unloaded();
        let w = f.app.world_mut();
        let view = chat_view(w, "b");
        w.resource_mut::<Notes>().unwrap().sources.scope = Some("a".into());
        crate::navigation::follow(w, view, "medousa://vault/folder/same.md#Deep%20Heading");
        auxiliary::dispatch(w);
        assert!(matches!(command(&mut f.a).operation, Operation::Catalog(_)));
        assert!(matches!(command(&mut f.b).operation, Operation::Catalog(_)));
        let roots = command(&mut f.b);
        assert!(matches!(roots.operation, Operation::LinkRoots));
        assert_eq!(roots.target(), Some(("b", Some(22))));
        assert!(selected_path(w).is_none());
        assert!(w.resource::<Notes>().unwrap().sources.roots("b").is_none());
        assert_eq!(
            w.resource::<crate::ui::Model>().unwrap().chat.status,
            "Original chat status"
        );
        reply(
            w,
            roots,
            Response::LinkRoots(catalog(&[("Personal", "Laptop", DATE)]).roots),
        );

        let key = vault("b", "Personal").key("folder/same.md");
        let n = w.resource::<Notes>().unwrap();
        assert_eq!(n.selected.as_ref(), Some(&key));
        assert_eq!(
            n.pending_heading,
            Some((key.clone(), "Deep Heading".into()))
        );
        assert_eq!(n.sources.scope.as_deref(), Some("a"));
        assert_eq!(
            w.resource::<crate::ui::Model>().unwrap().chat.status,
            "Original chat status"
        );
        auxiliary::dispatch(w);
        let load = command(&mut f.b);
        assert!(matches!(load.operation, Operation::Load(ref path) if path == &key));
        assert_eq!(load.target(), Some(("b", Some(22))));
        assert!(f.a.try_recv().is_err());
    }

    #[test]
    fn chat_link_does_not_guess_from_a_stale_single_root_or_other_scope() {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        w.resource_mut::<Notes>().unwrap().sources.scope = Some("a".into());
        let view = chat_view(w, "b");
        crate::navigation::follow(w, view, "medousa://vault/same.md");
        auxiliary::dispatch(w);
        let roots = command(&mut f.b);
        assert!(matches!(roots.operation, Operation::LinkRoots));
        reply(
            w,
            roots,
            Response::LinkRoots(
                catalog(&[
                    ("Personal", "Laptop", DATE),
                    ("Archive", "Also configured", DATE),
                ])
                .roots,
            ),
        );
        let n = w.resource::<Notes>().unwrap();
        assert!(n.pending_link.is_none());
        assert!(n.selected.is_none());
        assert!(n.loads.is_empty());
        assert!(n.queue.is_empty());
        assert!(
            w.resource::<crate::ui::Model>()
                .unwrap()
                .chat
                .status
                .contains("ambiguous")
        );
        assert!(f.a.try_recv().is_err());
    }

    #[test]
    fn deferred_link_replies_cannot_override_newer_navigation_or_surface_exit() {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        let view = chat_view(w, "b");
        let single = || Response::LinkRoots(catalog(&[("Personal", "Laptop", DATE)]).roots);
        crate::navigation::follow(w, view, "medousa://vault/old.md#Old");
        auxiliary::dispatch(w);
        let old = command(&mut f.b);
        crate::navigation::follow(w, view, "medousa://vault/new.md#New");
        auxiliary::dispatch(w);
        let new = command(&mut f.b);
        reply(w, old, single());
        assert!(selected_path(w).is_none());
        reply(w, new, single());
        let new_key = vault("b", "Personal").key("new.md");
        assert_eq!(selected_path(w).as_ref(), Some(&new_key));
        auxiliary::dispatch(w);
        assert!(matches!(command(&mut f.b).operation, Operation::Load(_)));

        for leave in [false, true] {
            crate::navigation::follow(w, view, "medousa://vault/ignored.md");
            auxiliary::dispatch(w);
            let old = command(&mut f.b);
            let sidebar_key = vault("a", "Personal").key("folder/same.md");
            if leave {
                crate::surfaces::select(w, crate::surfaces::SurfaceId::Chat);
                crate::surfaces::select(w, crate::surfaces::SurfaceId::Notes);
            } else {
                click(w, Action::Open(sidebar_key.clone()));
            }
            reply(w, old, single());
            assert_eq!(selected_path(w), Some(sidebar_key));
        }
    }

    #[test]
    fn link_discovery_fails_closed_on_removed_owner_changed_route_and_unknown_vault() {
        for mode in ["removed", "route", "vault"] {
            let mut f = Fixture::new();
            let w = f.app.world_mut();
            let origin = if mode == "vault" {
                LinkOrigin::Note(vault("b", "Unknown").key("source.md"))
            } else {
                LinkOrigin::Other
            };
            open_link(w, "b", origin, "same.md".into(), None);
            auxiliary::dispatch(w);
            let roots = command(&mut f.b);
            assert!(matches!(roots.operation, Operation::LinkRoots));
            match mode {
                "removed" => workshops::remove_browse_fixture(w, "b"),
                "route" => f.b = workshops::attach_browse_fixture(w, "b", 23),
                _ => (),
            }
            reply(
                w,
                roots,
                Response::LinkRoots(catalog(&[("Personal", "Laptop", DATE)]).roots),
            );
            let n = w.resource::<Notes>().unwrap();
            assert!(n.pending_link.is_none(), "{mode}");
            assert!(n.selected.is_none(), "{mode}");
            assert!(n.loads.is_empty(), "{mode}");
            if mode == "vault" {
                assert!(
                    n.errors[&vault("b", "Unknown").key("source.md")].contains("isn't set up")
                );
            }
        }
    }

    #[test]
    fn all_workshops_clears_missing_folder_but_preserves_draft_and_exact_save() {
        for remove_owner in [false, true] {
            let mut f = Fixture::new();
            let w = f.app.world_mut();
            let folder = vault("b", "Personal");
            let key = folder.key("folder/same.md");
            click(w, Action::Open(key.clone()));
            auxiliary::dispatch(w);
            reply(
                w,
                command(&mut f.b),
                Response::Loaded(response("folder/same.md", "Original", Some("version"))),
            );
            edit(w, &key, "Unsaved draft");
            click(w, Action::Folder(Some(folder.clone())));
            click(w, Action::Save);
            auxiliary::dispatch(w);
            let save = command(&mut f.b);
            assert!(matches!(save.operation, Operation::Save { ref path, .. } if path == &key));
            assert_eq!(save.target(), Some(("b", Some(22))));

            click(w, Action::Refresh);
            auxiliary::dispatch(w);
            let failed = command(&mut f.b);
            apply(
                w,
                NoteUpdate {
                    command: failed,
                    result: Err("temporary failure".into()),
                },
            );
            assert_eq!(
                w.resource::<Notes>().unwrap().sources.folder.as_ref(),
                Some(&folder)
            );

            if remove_owner {
                f._chat[1].close();
                sources::sync(w);
                assert_eq!(
                    w.resource::<Notes>().unwrap().sources.folder.as_ref(),
                    Some(&folder)
                );
                workshops::remove_browse_fixture(w, "b");
                sources::sync(w);
            } else {
                click(w, Action::Refresh);
                auxiliary::dispatch(w);
                let stale = command(&mut f.b);
                click(w, Action::Refresh);
                auxiliary::dispatch(w);
                let current = command(&mut f.b);
                reply(
                    w,
                    stale,
                    Response::Catalog(catalog(&[("Different", "Stale", DATE)])),
                );
                assert_eq!(
                    w.resource::<Notes>().unwrap().sources.folder.as_ref(),
                    Some(&folder)
                );
                reply(
                    w,
                    current,
                    Response::Catalog(catalog(&[("Different", "New vault", DATE)])),
                );
            }
            let n = w.resource::<Notes>().unwrap();
            assert!(n.sources.scope.is_none());
            assert!(n.sources.folder.is_none());
            assert!(matches!(n.browse, Browse::Recent));
            assert!(n.group.is_none() && n.expanded.is_empty());
            assert_eq!(n.selected.as_ref(), Some(&key));
            assert_eq!(n.core.get(&key).unwrap().content, "Unsaved draft");
            assert!(n.core.get(&key).unwrap().dirty);
            if remove_owner {
                assert!(n.uncertain.contains(&key));
            } else {
                assert_eq!(n.saves.get(&key), Some(&save.serial));
            }
        }
    }

    #[test]
    fn recent_uses_timestamps_and_preserves_same_paths_and_vault_ids() {
        let mut f = Fixture::new();
        let n = f.app.world_mut().resource_mut::<Notes>().unwrap();
        let rows = n.sources.rows(false, "");
        assert_eq!(
            rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["Laptop notes", "Archive notes", "Studio notes"]
        );
        assert_eq!(rows[0].path, vault("b", "Personal").key("folder/same.md"));
        assert_eq!(n.sources.details(false), ["Field kit — Disconnected"]);
        let (rows, _) = library_model(n);
        assert!(
            rows.iter()
                .any(|r| r.secondary.contains("Studio · Archive"))
        );
    }
    fn labels(n: &mut Notes) -> Vec<String> {
        let (nodes, _) = library_model(n);
        nodes.into_iter().map(|node| node.label).collect()
    }
    /// Studio has Personal and Archive; Laptop has its own Personal.
    fn mixed() -> Fixture {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        click(w, Action::Refresh);
        auxiliary::dispatch(w);
        let note = |path: &str, title: &str, kind: &str, tags: &[&str]| {
            serde_json::from_value::<VaultNoteSummary>(json!({
                "path": path, "title": title, "kind": kind, "tags": tags,
                "modified_at_utc": DATE,
            }))
            .unwrap()
        };
        let mut studio = catalog(&[("Personal", "", DATE), ("Archive", "", DATE)]);
        studio.notes = HashMap::from([
            (
                "Personal".into(),
                vec![
                    note("journal/monday.md", "Monday", "", &["Home", "medousa"]),
                    note("projects/app/plan.md", "Plan", "project", &["work", "home"]),
                ],
            ),
            (
                "Archive".into(),
                vec![note("old.md", "Old", "note", &["work"])],
            ),
        ]);
        let mut laptop = catalog(&[("Personal", "", DATE)]);
        laptop.notes = HashMap::from([(
            "Personal".into(),
            vec![note("projects/app/trip.md", "Trip", "projects", &[])],
        )]);
        let (a, b) = (command(&mut f.a), command(&mut f.b));
        reply(w, a, Response::Catalog(studio));
        reply(w, b, Response::Catalog(laptop));
        f
    }
    #[test]
    fn kinds_and_tags_collect_notes_across_workshops() {
        let mut f = mixed();
        let w = f.app.world_mut();
        click(w, Action::Browse(Browse::Kind));
        let n = w.resource_mut::<Notes>().unwrap();
        let (nodes, expanded) = library_model(n);
        assert_eq!(
            nodes.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(),
            ["Daily", "Monday", "Project", "Plan", "Trip", "Note", "Old"]
        );
        assert_eq!(nodes[2].badge, "2");
        assert_eq!(nodes[4].parent, Some(nodes[2].id));
        assert_eq!(expanded.len(), 3);
        click(w, Action::Browse(Browse::Tags));
        let n = w.resource_mut::<Notes>().unwrap();
        let (nodes, expanded) = library_model(n);
        // One heading per tag whatever its case, Medousa's own tags last.
        assert_eq!(
            nodes.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(),
            [
                "#Home", "Monday", "Plan", "#work", "Old", "Plan", "#medousa", "Monday"
            ]
        );
        assert!(expanded.is_empty());
        let ids: std::collections::HashSet<_> = nodes.iter().map(|v| v.id).collect();
        assert_eq!(ids.len(), nodes.len());
    }
    #[test]
    fn workshop_vault_group_and_view_filters_combine() {
        let mut f = mixed();
        let w = f.app.world_mut();
        click(w, Action::Group(Some("projects/")));
        click(w, Action::Browse(Browse::Kind));
        let n = w.resource_mut::<Notes>().unwrap();
        assert_eq!(labels(n), ["Project", "Plan", "Trip"]);
        click(w, Action::Folder(Some(vault("a", "Personal"))));
        let n = w.resource_mut::<Notes>().unwrap();
        assert_eq!(labels(n), ["Project", "Plan"]);
        click(w, Action::Browse(Browse::Recent));
        let n = w.resource_mut::<Notes>().unwrap();
        assert_eq!(labels(n), ["Plan"]);
        assert_eq!(n.sources.folder, Some(vault("a", "Personal")));
        click(w, Action::Group(Some("//other")));
        click(w, Action::Folder(None));
        let n = w.resource_mut::<Notes>().unwrap();
        assert_eq!(labels(n), ["Old"]);
        // Search results answer to the same filters.
        click(w, Action::Folder(Some(vault("b", "Personal"))));
        let n = w.resource_mut::<Notes>().unwrap();
        assert!(labels(n).is_empty());
        assert_eq!(library_empty_text(n, false), "No matching notes");
        // Filters narrow the sidebar only, not the command center.
        assert_eq!(recent_notes(w).len(), 4);
    }
    #[test]
    fn folders_of_every_vault_stay_apart_and_fold_separately() {
        let mut f = mixed();
        let w = f.app.world_mut();
        click(w, Action::Browse(Browse::Folders));
        let n = w.resource_mut::<Notes>().unwrap();
        let (nodes, expanded) = library_model(n);
        let roots: Vec<_> = nodes.iter().filter(|v| v.parent.is_none()).collect();
        assert_eq!(
            roots.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(),
            ["Studio · Personal", "Studio · Archive", "Laptop · Personal"]
        );
        assert_eq!(expanded.len(), 3);
        assert_eq!(nodes.iter().filter(|v| v.label == "app").count(), 2);
        // Opening a note reveals it in its own vault alone.
        let key = vault("b", "Personal").key("projects/app/trip.md");
        click(w, Action::Open(key));
        let n = w.resource_mut::<Notes>().unwrap();
        let (_, expanded) = library_model(n);
        assert_eq!(expanded.len(), 5);
        // One vault needs no row of its own.
        click(w, Action::Folder(Some(vault("b", "Personal"))));
        let n = w.resource_mut::<Notes>().unwrap();
        let (nodes, _) = library_model(n);
        assert_eq!(nodes[0].label, "projects");
        assert!(nodes[0].parent.is_none());
        assert_eq!(nodes.len(), 3);
    }
    #[test]
    fn an_open_note_leaves_closed_tags_closed() {
        let mut f = mixed();
        let w = f.app.world_mut();
        click(
            w,
            Action::Open(vault("a", "Personal").key("projects/app/plan.md")),
        );
        click(w, Action::Browse(Browse::Tags));
        let n = w.resource::<Notes>().unwrap();
        let tree = n.tree.unwrap();
        assert_eq!(tree.visible_count(w), 3);
        assert_eq!(tree.selected(w), None);
        let n = w.resource_mut::<Notes>().unwrap();
        filters::set_open(n, "group:tag:work".into(), true);
        n.redraw = true;
        tick(w);
        let n = w.resource::<Notes>().unwrap();
        assert_eq!(tree.visible_count(w), 5);
        let row = tree.selected(w).unwrap();
        assert!(n.tree_paths[&row].contains("plan.md"));
    }
    #[test]
    fn picking_another_workshop_keeps_group_and_view() {
        let mut f = mixed();
        let w = f.app.world_mut();
        click(w, Action::Folder(Some(vault("a", "Archive"))));
        click(w, Action::Group(Some("projects/")));
        click(w, Action::Browse(Browse::Kind));
        sidebar::pick_scope(w, Some("b".into()));
        let n = w.resource_mut::<Notes>().unwrap();
        assert!(n.sources.folder.is_none());
        assert_eq!(labels(n), ["Project", "Trip"]);
    }
    #[test]
    fn folder_selection_and_saved_workspace_reference_do_not_rebind_editor() {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        let key = vault("b", "Personal").key("folder/same.md");
        assert!(!workspace_open_owned(w, "b", None, "folder/same.md"));
        assert!(workspace_open_owned(
            w,
            "b",
            Some("Personal"),
            "folder/same.md"
        ));
        auxiliary::dispatch(w);
        let read = command(&mut f.b);
        assert_eq!(read.target(), Some(("b", Some(22))));
        click(w, Action::Folder(Some(vault("a", "Archive"))));
        reply(
            w,
            read,
            Response::Loaded(response(
                "folder/same.md",
                "Laptop original",
                Some("version"),
            )),
        );
        edit(w, &key, "Laptop draft");
        click(w, Action::Save);
        auxiliary::dispatch(w);
        let save = command(&mut f.b);
        assert!(
            matches!(save.operation,Operation::Save { path, content, .. } if path == key && content == "Laptop draft")
        );
        assert!(f.a.try_recv().is_err());
        let n = w.resource::<Notes>().unwrap();
        assert_eq!(n.sources.rows(true, "").len(), 1);
        assert_eq!(n.sources.rows(true, "")[0].title, "Archive notes");
        assert_eq!(n.selected.as_deref(), Some(key.as_str()));
        assert_ne!(
            workspace_resource(&key, None),
            workspace_resource(&vault("a", "Personal").key("folder/same.md"), None)
        );
    }
    #[test]
    fn reconnect_rejects_old_save_and_removal_never_switches_draft() {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        let key = vault("b", "Personal").key("folder/same.md");
        click(w, Action::Open(key.clone()));
        auxiliary::dispatch(w);
        reply(
            w,
            command(&mut f.b),
            Response::Loaded(response("folder/same.md", "Original", Some("old"))),
        );
        edit(w, &key, "Draft");
        click(w, Action::Save);
        auxiliary::dispatch(w);
        let save = command(&mut f.b);
        f.b = workshops::attach_browse_fixture(w, "b", 23);
        sources::sync(w);
        reply(
            w,
            save,
            Response::Saved(write("folder/same.md", Some("Draft"), Some("not current"))),
        );
        assert!(w.resource::<Notes>().unwrap().uncertain.contains(&key));
        click(w, Action::Check);
        auxiliary::dispatch(w);
        let _refresh = command(&mut f.b);
        let read = command(&mut f.b);
        assert_eq!(read.target(), Some(("b", Some(23))));
        workshops::remove_browse_fixture(w, "b");
        sources::sync(w);
        reply(
            w,
            read,
            Response::Loaded(response("folder/same.md", "Wrong snapshot", Some("late"))),
        );
        let n = w.resource::<Notes>().unwrap();
        assert_eq!(n.core.get(&key).unwrap().content, "Draft");
        assert_eq!(n.selected.as_deref(), Some(key.as_str()));
        assert!(
            n.sources
                .rows(false, "")
                .iter()
                .all(|r| sources::reference(&r.path).unwrap().0.owner == "a")
        );
    }
    #[test]
    fn failed_root_retains_healthy_and_cached_rows_and_late_search_is_ignored() {
        let mut f = Fixture::new();
        let w = f.app.world_mut();
        for query in ["older", "latest"] {
            let field = w.resource::<Notes>().unwrap().search.unwrap();
            w.get_mut::<Label>(field).unwrap().text = query.into();
            tick(w);
            auxiliary::dispatch(w);
        }
        let old = command(&mut f.a);
        let new = command(&mut f.a);
        let mut partial = catalog(&[
            ("Personal", "Latest result", "2026-11-02T00:00:00Z"),
            ("Archive", "ignored", "2026-11-01T00:00:00Z"),
        ]);
        partial.notes.remove("Archive");
        partial
            .errors
            .insert("Archive".into(), "Unavailable".into());
        reply(w, new, Response::Catalog(partial));
        reply(
            w,
            old,
            Response::Catalog(catalog(&[("Personal", "Stale", "2026-11-01T00:00:00Z")])),
        );
        let n = w.resource::<Notes>().unwrap();
        assert!(
            n.sources
                .details(true)
                .iter()
                .any(|line| line.contains("Archive — Unavailable"))
        );
        assert_eq!(n.sources.rows(false, "latest")[0].title, "Latest result");
        assert_eq!(n.sources.rows(false, "").len(), 3);
    }
    #[test]
    fn version_requires_exact_daemon_root_not_unqualified_content_hash() {
        use base64::Engine;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode("v1\n/vault/Personal\nuser\n1\ndigest");
        assert!(sources::version_matches(Some(&token), "/vault/Personal"));
        assert!(!sources::version_matches(Some(&token), "/vault/Archive"));
        assert!(!sources::version_matches(Some("digest"), "/vault/Personal"));
    }
    use management::{Action as Manage, Command as Managed};
    fn manage(w: &mut World, a: Manage) {
        click(w, Action::Manage(a));
    }
    fn typed(w: &mut World, text: &str) {
        let input = w.resource::<Notes>().unwrap().management.input.unwrap();
        w.get_mut::<Label>(input).unwrap().text = text.into();
    }
    /// The buttons of the open form or list.
    fn offered(w: &World) -> Vec<Manage> {
        let n = w.resource::<Notes>().unwrap();
        let mut ids: Vec<_> = n.management.actions.iter().collect();
        ids.sort_by_key(|(id, _)| **id);
        ids.into_iter()
            .filter_map(|(_, a)| match a {
                Action::Manage(Manage::Close) => None,
                Action::Manage(a) => Some(a.clone()),
                _ => None,
            })
            .collect()
    }
    fn sent(w: &mut World, rx: &mut Rx) -> (NoteCommand, Managed) {
        auxiliary::dispatch(w);
        let c = command(rx);
        let Operation::Manage(m) = &c.operation else {
            panic!("expected a vault operation");
        };
        let m = m.clone();
        (c, m)
    }
    fn quiet(w: &mut World, rx: &mut Rx) -> bool {
        auxiliary::dispatch(w);
        rx.try_recv().is_err()
    }
    fn titles(w: &World) -> Vec<String> {
        let n = w.resource::<Notes>().unwrap();
        let rows = n.sources.rows(true, "");
        rows.into_iter().map(|r| r.path).collect()
    }
    #[test]
    fn a_note_is_created_in_the_vault_chosen_for_it() {
        let mut f = mixed();
        let w = f.app.world_mut();
        manage(w, Manage::New(String::new()));
        // One per workshop: only its active vault takes new notes.
        let choices: Vec<_> = offered(w)
            .into_iter()
            .map(|a| match a {
                Manage::CreateIn(v) => v,
                _ => panic!("expected only vaults"),
            })
            .collect();
        assert_eq!(choices.len(), 2);
        assert!(choices.contains(&vault("a", "Personal")));
        assert!(choices.contains(&vault("b", "Personal")));
        typed(w, "../escape.md");
        manage(w, Manage::CreateIn(vault("b", "Personal")));
        assert!(quiet(w, &mut f.b));

        manage(w, Manage::New(String::new()));
        typed(w, "ideas/new.md");
        manage(w, Manage::CreateIn(vault("b", "Personal")));
        let key = vault("b", "Personal").key("ideas/new.md");
        let (c, m) = sent(w, &mut f.b);
        assert!(matches!(m, Managed::Create(k) if k == key));
        assert_eq!(c.target.as_ref().unwrap().root.as_deref(), Some("Personal"));
        assert!(quiet(w, &mut f.a));
        let mut made = write("ideas/new.md", Some("# new"), Some("v1"));
        made.created = true;
        reply(w, c, Response::Managed(serde_json::to_value(made).unwrap()));
        // Listed at once, and opened from the vault it was made in.
        assert!(titles(w).contains(&key));
        auxiliary::dispatch(w);
        let opened = command(&mut f.b);
        assert!(matches!(&opened.operation, Operation::Load(k) if *k == key));
        assert!(quiet(w, &mut f.a));
    }
    #[test]
    fn a_folder_row_starts_notes_in_its_own_vault() {
        let mut f = mixed();
        let w = f.app.world_mut();
        manage(w, Manage::New(sources::folder_key(Some(&vault("a", "Personal")), "journal")));
        assert!(matches!(&offered(w)[..], [Manage::CreateIn(v)] if *v == vault("a", "Personal")));
        let input = w.resource::<Notes>().unwrap().management.input.unwrap();
        assert_eq!(w.get::<Label>(input).unwrap().text, "journal/");
        // The other vault isn't active, so its workshop would put it elsewhere.
        manage(w, Manage::New(sources::folder_key(Some(&vault("a", "Archive")), "")));
        assert!(offered(w).is_empty());
        manage(w, Manage::CreateIn(vault("a", "Archive")));
        manage(
            w,
            Manage::ConfirmDelete(vault("a", "Archive").key("old.md")),
        );
        manage(w, Manage::TrashOf(vault("a", "Archive")));
        assert!(quiet(w, &mut f.a) && quiet(w, &mut f.b));
    }
    #[test]
    fn trash_and_restore_stay_with_the_notes_vault() {
        let mut f = mixed();
        let w = f.app.world_mut();
        let key = vault("a", "Personal").key("journal/monday.md");
        manage(w, Manage::ConfirmDelete(key.clone()));
        let (c, m) = sent(w, &mut f.a);
        assert!(matches!(m, Managed::Delete(k) if k == key));
        let gone = json!({"path": "journal/monday.md", "deleted": true});
        reply(w, c, Response::Managed(gone));
        assert!(!titles(w).contains(&key));

        manage(w, Manage::TrashOf(vault("a", "Personal")));
        let (c, m) = sent(w, &mut f.a);
        assert!(matches!(m, Managed::Trash(Some(v)) if v == vault("a", "Personal")));
        let entries = json!({"entries": [{"path": "journal/monday.md", "trashed_at": null}]});
        reply(w, c, Response::Managed(entries));
        let restore = offered(w).pop().unwrap();
        assert!(matches!(&restore, Manage::Restore(k) if *k == key));
        manage(w, restore);
        let (c, m) = sent(w, &mut f.a);
        assert!(matches!(m, Managed::Restore(k) if k == key));
        let back = json!({"path": "journal/monday.md", "restored": true});
        reply(w, c, Response::Managed(back));
        assert!(quiet(w, &mut f.a), "the workshop's list is still cached");

        // Read again once that cache has run out, and only once.
        assert!(w.resource_mut::<Notes>().unwrap().sources.refresh_due());
        tick(w);
        auxiliary::dispatch(w);
        for rx in [&mut f.a, &mut f.b] {
            assert!(matches!(command(rx).operation, Operation::Catalog(_)));
        }
        assert!(!w.resource_mut::<Notes>().unwrap().sources.refresh_due());
    }
    #[test]
    fn a_titled_note_goes_to_the_only_vault_or_asks_which() {
        let mut f = mixed();
        let w = f.app.world_mut();
        create_titled(w, "Plans/Launch");
        tick(w);
        assert!(quiet(w, &mut f.a) && quiet(w, &mut f.b));
        assert_eq!(offered(w).len(), 2);
        let input = w.resource::<Notes>().unwrap().management.input.unwrap();
        assert_eq!(w.get::<Label>(input).unwrap().text, "Plans/Launch.md");

        w.resource_mut::<Notes>().unwrap().sources.folder = Some(vault("b", "Personal"));
        create_titled(w, "Plans/Launch");
        tick(w);
        let (_, m) = sent(w, &mut f.b);
        let key = vault("b", "Personal").key("Plans/Launch.md");
        assert!(matches!(m, Managed::Create(k) if k == key));
        tick(w);
        assert!(quiet(w, &mut f.a) && quiet(w, &mut f.b));
    }
    #[test]
    fn a_titled_note_waits_for_every_workshop_to_list_its_vaults() {
        let mut f = Fixture::unloaded();
        let w = f.app.world_mut();
        create_titled(w, "Launch");
        tick(w);
        auxiliary::dispatch(w);
        let (a, b) = (command(&mut f.a), command(&mut f.b));
        reply(w, a, Response::Catalog(catalog(&[("Personal", "", DATE)])));
        assert!(quiet(w, &mut f.a), "the other workshop may have one too");
        reply(w, b, Response::Catalog(catalog(&[("Personal", "", DATE)])));
        tick(w);
        assert_eq!(offered(w).len(), 2);
    }
    #[test]
    fn menus_offer_new_and_trash_only_in_an_active_vault() {
        use crate::menus::tests::{labels, right_click};
        let mut f = mixed();
        for _ in 0..4 {
            f.app.update();
        }
        let key = vault("a", "Personal").key("journal/monday.md");
        let at = tree_row(f.app.world(), &format!("note:{key}"));
        right_click(&mut f.app, at);
        let active = labels(f.app.world());
        assert!(active.iter().any(|l| l == "New note here…"));
        assert!(active.iter().any(|l| l == "Move to trash…"));

        let mut f = mixed();
        for _ in 0..4 {
            f.app.update();
        }
        let key = vault("a", "Archive").key("old.md");
        let at = tree_row(f.app.world(), &format!("note:{key}"));
        right_click(&mut f.app, at);
        let other = labels(f.app.world());
        assert!(other.iter().any(|l| l == "Rename or move…"));
        assert!(!other.iter().any(|l| l.contains("New note") || l.contains("trash")));
    }
    /// A workshop answering each request in turn; returns the request heads.
    fn workshop(
        replies: Vec<serde_json::Value>,
    ) -> (MedousaClient, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = std::thread::spawn(move || {
            let mut seen = vec![];
            for body in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let wait = Some(std::time::Duration::from_secs(5));
                stream.set_read_timeout(wait).unwrap();
                let mut bytes = vec![];
                loop {
                    let mut buf = [0; 1024];
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&bytes).to_lowercase();
                    let Some((head, rest)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let size = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                        .unwrap_or(0);
                    if rest.len() >= size {
                        break;
                    }
                }
                seen.push(String::from_utf8(bytes).unwrap());
                let body = body.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            seen
        });
        (MedousaClient::new(origin), task)
    }
    fn run(client: &MedousaClient, c: &Managed, root: &str) -> Result<serde_json::Value, String> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(management::execute_target(client, c, Some(root)))
    }
    #[test]
    fn changes_reach_the_workshop_only_while_their_vault_is_active() {
        let active = |id: &str| {
            let roots = ["Personal", "Archive"].map(|r| {
                json!({"id": r, "label": r, "path": format!("/vault/{r}"),
                    "isDefault": r == "Personal", "active": r == id})
            });
            json!({"activeRootId": id, "roots": roots})
        };
        let key = vault("a", "Personal").key("ideas/new.md");
        let delete = Managed::Delete(key.clone());
        let gone = json!({"path": "ideas/new.md", "deleted": true});

        // Another vault became active first: nothing is asked of it.
        let (client, task) = workshop(vec![active("Archive")]);
        assert!(run(&client, &delete, "Personal").is_err());
        assert_eq!(task.join().unwrap().len(), 1);

        let (client, task) = workshop(vec![active("Personal"), gone.clone(), active("Personal")]);
        assert!(run(&client, &delete, "Personal").is_ok());
        let seen = task.join().unwrap();
        assert!(seen[1].starts_with("DELETE ") && !seen[1].contains("note-ref"));

        // It changed underneath the request: not confirmed.
        let (client, task) = workshop(vec![active("Personal"), gone, active("Archive")]);
        assert!(run(&client, &delete, "Personal").is_err());
        task.join().unwrap();

        // A new note's version names the vault that holds it.
        use base64::Engine;
        for (at, ok) in [("/vault/Personal", true), ("/vault/Archive", false)] {
            let token = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(format!("v1\n{at}\nuser\n1\ndigest"));
            let made = write("ideas/new.md", Some("# new"), Some(&token));
            let (client, task) =
                workshop(vec![active("Personal"), serde_json::to_value(made).unwrap()]);
            let result = run(&client, &Managed::Create(key.clone()), "Personal");
            assert_eq!(result.is_ok(), ok, "{at}");
            let seen = task.join().unwrap();
            assert!(seen[1].starts_with("POST ") && seen[1].contains("ideas/new.md"));
            assert!(!seen[1].contains("note-ref"));
        }
        // And never on behalf of a vault other than the one it was sent for.
        let (client, _) = workshop(vec![]);
        assert!(run(&client, &delete, "Archive").is_err());
    }
    #[test]
    #[ignore = "Offscreen Notes workspace acceptance"]
    fn notes_workshop_visual_smoke() {
        let mut f = mixed();
        let w = f.app.world_mut();
        w.insert_resource(rndr_ui::InteractionMotion::snap());
        w.insert_resource(
            std::sync::Arc::new(rndr_render::ParleyText::new()) as std::sync::Arc<dyn TextEngine>
        );
        publish_system_appearance(
            w,
            SystemAppearance {
                dark: Some(true),
                ..Default::default()
            },
        );
        click(
            w,
            Action::Open(vault("a", "Personal").key("projects/app/plan.md")),
        );
        auxiliary::dispatch(w);
        reply(
            w,
            command(&mut f.a),
            Response::Loaded(response(
                "projects/app/plan.md",
                "# Plan\n\nA stored Markdown note.",
                Some("version"),
            )),
        );
        let out = std::env::var_os("NOTES_SMOKE_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| f.dir.path().join("verification"));
        std::fs::create_dir_all(&out).unwrap();
        let mut exporter = rndr_render::Exporter::new().unwrap();
        let mut shoot = |app: &mut App, name| {
            for _ in 0..4 {
                rndr_paint::frame(app);
            }
            let (_, frame) = rndr_paint::frame_with_snapshot_frame(app, |world, frame| {
                exporter
                    .render_frame(Some(world), frame, 1200, 850, 1.)
                    .unwrap()
            });
            image::save_buffer(
                out.join(name),
                &frame.rgba,
                frame.width,
                frame.height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        };
        shoot(&mut f.app, "notes-workshops.png");
        for (mode, name) in [
            (Browse::Folders, "notes-folders.png"),
            (Browse::Tags, "notes-tags.png"),
            (Browse::Kind, "notes-kind.png"),
        ] {
            click(f.app.world_mut(), Action::Browse(mode));
            shoot(&mut f.app, name);
        }
        let w = f.app.world_mut();
        let group = w
            .resource::<Notes>()
            .unwrap()
            .actions
            .values()
            .find(|a| matches!(a, Action::Picker(Picker::Group, _)))
            .unwrap()
            .clone();
        click(w, group);
        shoot(&mut f.app, "notes-groups.png");
        let w = f.app.world_mut();
        manage(w, Manage::New(String::new()));
        shoot(&mut f.app, "notes-new.png");
        manage(f.app.world_mut(), Manage::Close);
        let w = f.app.world_mut();
        let warning = w
            .resource::<Notes>()
            .unwrap()
            .actions
            .values()
            .find(|a| matches!(a, Action::Availability(_)))
            .unwrap()
            .clone();
        click(w, warning);
        shoot(&mut f.app, "notes-workshop-availability.png");
        assert!(
            crate::menus::tests::labels(f.app.world())
                .iter()
                .any(|s| s.contains("Retry"))
        );
    }
}
#[test]
fn a_note_only_workspace_opened_stays_out_of_notes_tabs() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "mine.md", "mine", Some("a"));
    // Workspace asks for theirs.md and keeps it out of Notes' tabs while it loads.
    workspace_hide(w, "owner", None, "theirs.md");
    load(w, "theirs.md", "theirs", Some("b"));
    // A Notes click would adopt it; this load stands in for Workspace's, so tuck again.
    w.resource_mut::<Notes>().unwrap().in_workspace.insert("theirs.md".into());
    let pane = w.resource::<Notes>().unwrap().views["theirs.md"].root;
    assert!(workspace_tucked(w).contains(&pane));
    leave_tucked(w);
    assert_eq!(
        w.resource::<Notes>().unwrap().selected.as_deref(),
        Some("mine.md")
    );
    // Closed in Workspace while clean: Notes closes it too.
    workspace_release(w, pane);
    let n = w.resource::<Notes>().unwrap();
    assert!(!n.tab_order.contains(&"theirs.md".to_owned()));
    assert!(n.tab_order.contains(&"mine.md".to_owned()));
}
#[test]
fn a_tucked_note_with_unsaved_text_stays_open_as_a_notes_tab() {
    let mut app = fixture();
    let w = app.world_mut();
    load(w, "mine.md", "mine", Some("a"));
    load(w, "theirs.md", "theirs", Some("b"));
    edit(w, "theirs.md", "theirs, edited in Workspace");
    w.resource_mut::<Notes>().unwrap().in_workspace.insert("theirs.md".into());
    let pane = w.resource::<Notes>().unwrap().views["theirs.md"].root;
    workspace_release(w, pane);
    let n = w.resource::<Notes>().unwrap();
    assert!(n.tab_order.contains(&"theirs.md".to_owned()));
    assert!(n.in_workspace.is_empty());
}
