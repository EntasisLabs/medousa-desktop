//! Read-only worker discovery; no UI state and no chat admission.
use medousa_types::{WorkCardDetail, WorkCardKind};

#[cfg(test)]
pub(super) async fn fetch(
    client: &medousa_sdk::MedousaClient,
    session: &str,
    known: &[(String, String)],
) -> Result<Vec<WorkCardDetail>, String> {
    let mut rows = Vec::new();
    let tail = fetch_progressive(client, session, known, |page| rows.extend(page)).await?;
    rows.extend(tail);
    Ok(rows)
}

pub(super) async fn fetch_progressive(
    client: &medousa_sdk::MedousaClient,
    session: &str,
    known: &[(String, String)],
    mut on_page: impl FnMut(Vec<WorkCardDetail>),
) -> Result<Vec<WorkCardDetail>, String> {
    use futures_util::{StreamExt, stream};
    let page = client
        .workspace()
        .list_cards(&medousa_types::WorkspaceCardsQuery {
            session_id: Some(session.into()),
            include_terminal: Some(true),
            limit: Some(100),
            ..Default::default()
        })
        .await
        .map_err(|_| {
            "Collaboration activity could not be refreshed. Recorded activity is still available."
                .to_string()
        })?;
    let changed = page.cards.into_iter().filter(|card| {
        !known
            .iter()
            .any(|(id, stamp)| id == &card.id.0 && stamp == &card.updated_at_utc.to_rfc3339())
    });
    let mut results = stream::iter(changed.map(|card| async move {
        let detail = client.workspace().get_card(&card.id.0).await;
        (card.id.0, detail)
    }))
    .buffer_unordered(4);
    let mut rows = Vec::new();
    let mut failure = None;
    let mut first = true;
    while let Some((id, result)) = results.next().await {
        let Ok(row) = result else {
            failure.get_or_insert(
                "Some collaboration activity could not be loaded. Retry to reconcile.",
            );
            continue;
        };
        if row.kind != WorkCardKind::TurnWorker {
            continue;
        }
        if row.card.id.0 != id
            || row.session_id.as_deref() != Some(session)
            || row.worker_transcript.as_ref().is_some_and(|full| {
                full.work_id != row.work_id.as_deref().unwrap_or(&id) || full.session_id != session
            })
        {
            failure = Some("Worker transcript identity did not match its parent conversation.");
            continue;
        }
        rows.push(row);
        if first || rows.len() >= 8 {
            on_page(std::mem::take(&mut rows));
            first = false;
        }
    }
    if let Some(message) = failure {
        if !rows.is_empty() {
            on_page(rows);
        }
        return Err(message.to_owned());
    }
    Ok(rows)
}
