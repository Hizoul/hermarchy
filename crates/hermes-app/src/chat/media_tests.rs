//! MEDIA: directive row tests (moved out of chat.rs, card t_b6967cef).

use super::*;

fn reducer_event(state: &mut EngineState, event: GatewayEvent) -> Vec<WriteAction> {
    reduce(state, &TimedEvent { seq: None, event })
}

#[test]
fn replayed_agent_rows_resolve_media_and_keep_the_raw_store_text() {
    let message = Message::new(
        "m1".into(),
        "s1".into(),
        Role::Assistant,
        "Chart ready.\nMEDIA: /srv/out/chart.png".into(),
        0,
    );
    let row = RowView::from_message(&message);
    assert_eq!(row.raw, "Chart ready.");
    assert!(!row.text.contains("MEDIA"), "{}", row.text);
    assert_eq!(row.media.len(), 1);
    assert!(row.media[0].image);
    assert_eq!(message.content, "Chart ready.\nMEDIA: /srv/out/chart.png");
}

#[test]
fn plain_agent_rows_carry_no_media() {
    let message = Message::new(
        "m2".into(),
        "s1".into(),
        Role::Assistant,
        "hi **there**".into(),
        0,
    );
    let row = RowView::from_message(&message);
    assert!(row.media.is_empty());
    assert_eq!(row.raw, "hi **there**");
}

#[test]
fn live_complete_resolves_media_and_persists_the_directive() {
    let mut state = EngineState::default();
    reducer_event(&mut state, GatewayEvent::MessageStart);
    reducer_event(
        &mut state,
        GatewayEvent::Token {
            text: "Report:\nMEDIA: /srv/report.pdf\n".into(),
        },
    );
    // Streaming rows keep the raw text until sealed.
    assert!(state.rows.iter().all(|r| r.media.is_empty()));
    let writes = reducer_event(
        &mut state,
        GatewayEvent::MessageComplete {
            text: "Report:\nMEDIA: /srv/report.pdf\n".into(),
            reasoning: None,
            completion_id: Some("c9".into()),
            usage: None,
        },
    );
    let persisted = writes
        .iter()
        .find_map(|w| match w {
            WriteAction::Persist(m) if m.role == Role::Assistant => Some(m.clone()),
            _ => None,
        })
        .expect("agent row persists");
    assert!(persisted.content.contains("MEDIA: /srv/report.pdf"));
    let view = state.rows.iter().find(|r| r.key == "c9").expect("view row");
    assert_eq!(view.raw, "Report:");
    assert!(!view.text.contains("MEDIA"), "{}", view.text);
    assert_eq!(view.media.len(), 1);
    assert!(!view.media[0].image);
    assert_eq!(view.media[0].name, "report.pdf");
}

#[test]
fn sealed_partials_resolve_media_when_the_turn_moves_on() {
    let mut state = EngineState::default();
    reducer_event(&mut state, GatewayEvent::MessageStart);
    reducer_event(
        &mut state,
        GatewayEvent::Token {
            text: "Here it is.\nMEDIA: /tmp/shot.png".into(),
        },
    );
    reducer_event(
        &mut state,
        GatewayEvent::ToolStart {
            name: Some("bash".into()),
            tool_id: Some("t1".into()),
            payload: json!({"command": "true"}),
        },
    );
    let sealed = state
        .rows
        .iter()
        .find(|r| r.kind == KIND_AGENT && r.raw == "Here it is.")
        .expect("sealed partial row");
    assert_eq!(sealed.media.len(), 1);
    assert_eq!(sealed.media[0].path, "/tmp/shot.png");
}
