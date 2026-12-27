use axum::Extension;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::auth::AuthenticatedProject;

#[derive(Debug, Clone)]
pub struct ChangeHint {
    pub project_id: String,
    pub server_sequence: u64,
}

#[derive(Debug, Serialize)]
struct WsNotification {
    #[serde(rename = "type")]
    kind: &'static str,
    server_sequence: u64,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    auth: AuthenticatedProject,
    Extension(notifier): Extension<broadcast::Sender<ChangeHint>>,
) -> impl IntoResponse {
    let project_id = auth.project_id.to_string();
    let rx = notifier.subscribe();
    ws.on_upgrade(move |socket| handle_socket(socket, project_id, rx))
}

async fn handle_socket(
    mut socket: WebSocket,
    project_id: String,
    mut rx: broadcast::Receiver<ChangeHint>,
) {
    loop {
        tokio::select! {
            recv = rx.recv() => {
                match recv {
                    Ok(hint) if hint.project_id == project_id => {
                        let payload = serde_json::to_string(&WsNotification {
                            kind: "changes_available",
                            server_sequence: hint.server_sequence,
                        })
                        .unwrap_or_default();

                        if socket.send(Message::Text(payload.into())).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let payload = serde_json::to_string(&WsNotification {
                            kind: "changes_available",
                            server_sequence: 0,
                        })
                        .unwrap_or_default();

                        if socket.send(Message::Text(payload.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }
}
