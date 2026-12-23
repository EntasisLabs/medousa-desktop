//! Connection's SSH servers: each saved server with a terminal, agent access
//! and its less common actions; then adding one, which reads the server's
//! identity before it can be trusted and saved.
use super::super::ssh;
use super::*;

pub(super) fn servers(w: &mut World, s: &mut State, page: Entity) {
    let body = group(
        w,
        page,
        "SSH servers",
        "Servers this workshop can reach. The workshop keeps the keys and runs ssh; nothing is installed on the server.",
    );
    let idle = s.ssh.busy.is_none() && s.ssh.reading.is_none();
    match s.ssh.targets.clone() {
        None if s.ssh.reading.is_some() => {
            quiet(w, body, "Reading saved servers…");
        }
        None => {}
        Some(Err(e)) => {
            quiet(w, body, &format!("Couldn’t read saved servers: {e}"));
        }
        Some(Ok(list)) if list.is_empty() && s.ssh.form.is_none() => {
            quiet(
                w,
                body,
                "No servers yet. Add one to open a terminal on it, or to ask Medousa to work there by name.",
            );
        }
        Some(Ok(list)) => {
            for t in &list {
                server(w, s, body, t, idle);
            }
        }
    }
    if let Some((note, good)) = s.ssh.note.clone() {
        let side = actions(w, body);
        if good {
            kit::status(w, side, &note, true);
        } else {
            label(w, side, &note, Typography::Label);
        }
    }
    match s.ssh.form.clone() {
        Some(form) => add_form(w, s, body, &form),
        None => {
            let side = actions(w, body);
            named_button(
                w,
                side,
                s,
                "Add server…",
                "Add an SSH server".into(),
                Action::SshAdd,
                true,
            );
        }
    }
}

/// One saved server: where it is, a terminal, agent access, and a menu.
fn server(w: &mut World, s: &mut State, body: Entity, t: &ssh::Target, idle: bool) {
    let name = &t.name;
    let testing = matches!(&s.ssh.busy, Some((_, ssh::Op::Test(id))) if id == &t.id);
    let removing = matches!(&s.ssh.busy, Some((_, ssh::Op::Remove(id))) if id == &t.id);
    let hint = match (testing, removing) {
        (true, _) => format!("{} · Testing…", t.address()),
        (_, true) => format!("{} · Removing…", t.address()),
        _ => t.address(),
    };
    let side = row(w, body, name, &hint);
    named_button(
        w,
        side,
        s,
        "Terminal",
        format!("Open a terminal on {name}"),
        Action::SshTerminal(t.id.clone()),
        !removing,
    );
    overflow(
        w,
        side,
        s,
        &format!("Options for {name}"),
        vec![
            offer(
                "Test connection",
                "Sign in and run a no-op",
                Action::SshTest(t.id.clone()),
                false,
            ),
            offer("Remove…", "", Action::SshRemove(t.id.clone()), false),
        ],
        idle,
    );
    let tag = text(w, side, "Agents", Typography::Secondary).unwrap();
    w.get_mut::<Layout>(tag).unwrap().width = Size::Hug;
    w.insert(
        tag,
        UiStyle {
            foreground: Some(Token::Tertiary.into()),
            ..Default::default()
        },
    );
    switch(
        w,
        side,
        s,
        &format!("Agents can use {name}"),
        t.agents,
        Action::SshAgents(t.id.clone(), !t.agents),
        idle,
    );
    let mode = t.policy.as_ref().map(|p| p.mode());
    use super::super::ssh_transfer::Mode;
    let hint = match mode {
        Some(Mode::Off) => "Off",
        Some(Mode::Full) => "Full — upload and download",
        Some(Mode::Restricted) => "Restricted — whitelist only",
        None => "Policy unsupported — update the daemon",
    };
    let hint = if t.supports_policy_updates() {
        hint
    } else {
        "Policy updates unavailable — update daemon"
    };
    let side = row(w, body, "File transfers", hint);
    switch(
        w,
        side,
        s,
        &format!("File transfers for {name}"),
        mode.is_some_and(|m| m != Mode::Off),
        Action::SshTransferMode(
            t.id.clone(),
            if mode == Some(Mode::Off) {
                Mode::Full
            } else {
                Mode::Off
            },
        ),
        idle && s.reading.is_empty() && t.supports_policy_updates(),
    );
    named_button(
        w,
        side,
        s,
        "Permissions…",
        format!("File permissions for {name}"),
        Action::SshTransferSelect(t.id.clone()),
        idle,
    );
    if s.ssh.selected.as_deref() == Some(&t.id) {
        transfers(w, s, body, t);
    }
    if s.ssh.confirm.as_deref() == Some(t.id.as_str()) {
        let side = actions(w, body);
        quiet(
            w,
            side,
            &format!("Remove {name}? The workshop forgets it and its trusted host key."),
        );
        named_button(
            w,
            side,
            s,
            "Cancel",
            format!("Keep {name}"),
            Action::CancelRemove,
            true,
        );
        removal(
            w,
            side,
            s,
            true,
            "Remove",
            format!("Remove {name}"),
            Action::SshRemove(t.id.clone()),
            idle,
        );
    }
}

/// Adding a server: where it is and who signs in, then its identity, read
/// by the workshop, to compare before trusting it.
fn add_form(w: &mut World, s: &mut State, body: Entity, form: &ssh::Form) {
    let p = well(w, body);
    label(w, p, "Add an SSH server", Typography::Emphasis);
    field(
        w,
        p,
        s,
        "ssh.name",
        "Name",
        "What you and Medousa call it.",
        "Media box",
        false,
    );
    field(
        w,
        p,
        s,
        "ssh.host",
        "Host",
        "Hostname or IP address.",
        "media.local",
        false,
    );
    field(w, p, s, "ssh.user", "Username", "", "dee", false);
    field(w, p, s, "ssh.port", "Port", "", "22", false);
    field(
        w,
        p,
        s,
        "ssh.key",
        "Key on the workshop",
        "Optional. Empty uses the workshop’s SSH agent.",
        "/Users/you/.ssh/id_ed25519",
        false,
    );
    switch_row(
        w,
        p,
        s,
        "Let Medousa agents use it",
        "Agents can run commands there when you ask them to.",
        form.agents,
        Action::SshFormAgents,
        true,
    );
    // Keys read for another address don't count: that address is checked.
    let current = ssh::config(&s.drafts, form.agents).ok();
    let inspection = form
        .inspection
        .clone()
        .filter(|i| current.as_ref().is_some_and(|c| i.matches(c)));
    if let Some(i) = &inspection {
        kit::part(w, p);
        label(w, p, "Server identity", Typography::Label);
        quiet(
            w,
            p,
            "Compare these with the server’s own before you trust it. On the server, run: ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub",
        );
        for f in &i.fingerprints {
            let (kind, print) = f.split_once(' ').unwrap_or(("", f));
            fact(w, p, kind, print);
        }
    }
    let row = actions(w, p);
    let busy = form.checking.is_some() || form.saving.is_some();
    named_button(
        w,
        row,
        s,
        "Cancel",
        "Cancel adding a server".into(),
        Action::SshCancel,
        form.saving.is_none(),
    );
    let (shown, spoken, a) = match (&inspection, form.checking, form.saving) {
        (_, Some(_), _) => ("Checking…", "Check server identity", Action::SshCheck),
        (_, _, Some(_)) => ("Saving…", "Trust and save", Action::SshSave),
        (Some(_), ..) => ("Trust & save", "Trust and save", Action::SshSave),
        (None, ..) => ("Check identity", "Check server identity", Action::SshCheck),
    };
    primary(w, row, s, shown, spoken.into(), a, !busy);
    if !form.note.is_empty() {
        let note = form.note.clone();
        label(w, p, &note, Typography::Label);
    }
}

fn grant_details(w: &mut World, p: Entity, grant: &super::super::ssh_transfer::Grant) {
    label(
        w,
        p,
        &format!("{:?} · {} bytes", grant.direction, grant.size_bytes),
        Typography::Label,
    );
    quiet(w, p, &format!("Workshop: {}", grant.local_path));
    quiet(w, p, &format!("SSH server: {}", grant.remote_path));
    quiet(w, p, &format!("SHA-256: {}", grant.sha256));
}

fn transfers(w: &mut World, s: &mut State, body: Entity, t: &ssh::Target) {
    use super::super::ssh_transfer::{Mode, PathKind, Policy, RuleDirection};
    let p = well(w, body);
    label(
        w,
        p,
        &format!("File transfer permissions · {}", t.name),
        Typography::Emphasis,
    );
    quiet(
        w,
        p,
        "Full access allows uploads and downloads anywhere the workshop computer's and SSH server's OS accounts can access. This is separate from SSH command access.",
    );
    let idle = s.reading.is_empty() && s.ssh.busy.is_none() && s.ssh.reading.is_none();
    let r = actions(w, p);
    named_button(
        w,
        r,
        s,
        "Refresh",
        "Refresh file permissions".into(),
        Action::SshTransferRefresh,
        idle,
    );
    named_button(
        w,
        r,
        s,
        "Close",
        "Close file permissions".into(),
        Action::SshTransferSelect(t.id.clone()),
        idle,
    );
    let Some(policy) = &t.policy else {
        quiet(
            w,
            p,
            "This daemon does not report supported file transfer policy. No policy changes can be made. Existing exact grants may still apply. Update the daemon to manage them.",
        );
        for grant in t.grants.iter().flatten() {
            grant_details(w, p, grant);
        }
        return;
    };
    let editable = idle && t.supports_policy_updates();
    if !t.supports_policy_updates() {
        quiet(
            w,
            p,
            "This daemon lacks atomic permission updates. Update it before changing transfer permissions.",
        );
    }
    if let Some(change) = s.ssh.review.clone() {
        label(
            w,
            p,
            &format!("Confirm {:?} access", change.policy.mode()),
            Typography::Emphasis,
        );
        if change.policy.mode() == Mode::Full {
            quiet(
                w,
                p,
                "Allow full bidirectional filesystem access within the respective OS permissions? This replaces all whitelist rules and legacy exact grants.",
            );
        } else {
            if let Policy::Restricted {
                rules,
                legacy_grants,
            } = &change.policy
            {
                for rule in rules {
                    rule_details(w, p, rule);
                }
                for grant in legacy_grants {
                    grant_details(w, p, grant);
                }
                if rules.is_empty() && legacy_grants.is_empty() {
                    quiet(w, p, "No paths allowed — all transfers denied.");
                }
            }
        }
        let r = actions(w, p);
        named_button(
            w,
            r,
            s,
            "Cancel",
            "Cancel file permission change".into(),
            Action::SshTransferCancel,
            true,
        );
        primary(
            w,
            r,
            s,
            "Confirm",
            "Confirm file permission change".into(),
            Action::SshTransferConfirm,
            editable,
        );
        return;
    }
    let r = actions(w, p);
    for (mode, name) in [
        (Mode::Full, "Full access"),
        (Mode::Restricted, "Restricted access"),
    ] {
        named_button(
            w,
            r,
            s,
            if policy.mode() == mode {
                if mode == Mode::Full {
                    "Full access ✓"
                } else {
                    "Restricted access ✓"
                }
            } else {
                name
            },
            name.into(),
            Action::SshTransferMode(t.id.clone(), mode),
            editable && policy.mode() != mode,
        );
    }
    if let Policy::Restricted {
        rules,
        legacy_grants,
    } = policy
    {
        quiet(
            w,
            p,
            "Both paths must match the same whitelist rule. Directories include subdirectories. Empty restrictions deny all transfers.",
        );
        for rule in rules {
            rule_details(w, p, rule);
            let r = actions(w, p);
            named_button(
                w,
                r,
                s,
                "Remove",
                format!("Remove rule {} → {}", rule.local.path, rule.remote.path),
                Action::SshTransferRemove(rule.clone()),
                editable,
            );
        }
        for (local, key, title, kind) in [
            (true, "transfer.local", "Workshop path", s.ssh.local_kind),
            (false, "transfer.remote", "Server path", s.ssh.remote_kind),
        ] {
            let r = actions(w, p);
            for (k, name) in [
                (PathKind::Directory, "Directory"),
                (PathKind::Exact, "Exact file"),
            ] {
                named_button(
                    w,
                    r,
                    s,
                    if k == kind {
                        if k == PathKind::Directory {
                            "Directory ✓"
                        } else {
                            "Exact file ✓"
                        }
                    } else {
                        name
                    },
                    format!("{title}: {name}"),
                    Action::SshTransferKind(local, k),
                    editable,
                );
            }
            field(
                w,
                p,
                s,
                key,
                title,
                "Absolute path on this filesystem.",
                "/home/operator/project",
                false,
            );
        }
        let r = actions(w, p);
        for (direction, name) in [
            (RuleDirection::Both, "Both"),
            (RuleDirection::Upload, "Upload"),
            (RuleDirection::Download, "Download"),
        ] {
            let shown = if s.ssh.direction == direction {
                format!("{name} ✓")
            } else {
                name.into()
            };
            named_button(
                w,
                r,
                s,
                &shown,
                format!("Transfer direction: {name}"),
                Action::SshTransferDirection(direction),
                editable,
            );
        }
        let r = actions(w, p);
        primary(
            w,
            r,
            s,
            "Review rule",
            "Review whitelist rule".into(),
            Action::SshTransferAdd,
            editable,
        );
        if !legacy_grants.is_empty() {
            label(w, p, "Legacy exact grants", Typography::Label);
            quiet(
                w,
                p,
                "These retain their original direction, exact paths, byte count and digest; they are not widened to whitelist entries.",
            );
            for grant in legacy_grants {
                grant_details(w, p, grant);
                let r = actions(w, p);
                named_button(
                    w,
                    r,
                    s,
                    "Revoke…",
                    format!("Revoke exact grant {}", grant.local_path),
                    Action::SshTransferRevoke(grant.clone()),
                    editable,
                );
            }
        }
    }
    quiet(
        w,
        p,
        "Switch File transfers off to revoke access, clear permissions and cancel active transfers. Already published files remain. SSH command access is independent.",
    );
}
fn rule_details(w: &mut World, p: Entity, rule: &super::super::ssh_transfer::Rule) {
    quiet(
        w,
        p,
        &format!(
            "{:?} · Workshop {:?}: {}",
            rule.direction, rule.local.kind, rule.local.path
        ),
    );
    quiet(
        w,
        p,
        &format!("Server {:?}: {}", rule.remote.kind, rule.remote.path),
    );
}
