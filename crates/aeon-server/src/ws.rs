use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::AppState;
use crate::auth::{ApiError, authenticate_token};

#[derive(Debug, Clone)]
pub struct ChangeHint {
    pub project_id: String,
    pub server_sequence: u64,
}

#[derive(Debug, Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
}

#[derive(Debug, Serialize)]
struct WsNotification {
    #[serde(rename = "type")]
    kind: &'static str,
    server_sequence: u64,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
    Extension(notifier): Extension<broadcast::Sender<ChangeHint>>,
) -> Result<Response, (StatusCode, Json<ApiError>)> {
    let header_token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty());

    let raw_token = header_token
        .or_else(|| query.token.as_deref().map(str::trim))
        .unwrap_or("");

    let auth = authenticate_token(&state.pool, raw_token).await?;
    let project_id = auth.project_id.to_string();
    let rx = notifier.subscribe();
    Ok(ws
        .on_upgrade(move |socket| handle_socket(socket, project_id, rx))
        .into_response())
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
