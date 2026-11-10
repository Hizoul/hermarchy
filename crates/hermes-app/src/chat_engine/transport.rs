//! Engine transport: the inbox, wire auth and ws-ticket mint, desktop notices. Moved out of chat_engine.rs (second pass); behaviour unchanged.

use super::*;

/// Engine inbox: strictly serial on the engine task (no shared locks).
pub(super) enum Inbox {
    Op(ChatOp),
    /// A WS frame classified by the T5 client, tagged with the client
    /// generation (stale forwarders of replaced clients drop).
    Incoming {
        generation: u64,
        incoming: WsIncoming,
    },
    Status {
        generation: u64,
        status: ConnectionStatus,
    },
    /// The event sink lagged — events were missed; the transcript resyncs.
    Lagged {
        generation: u64,
    },
    /// --chatsmoke canned fixture events (generation-free; the forwarder
    /// feeds THEM through the same inbox so the reducer stays serial).
    Fixture(GatewayEvent),
}

/// Per-generation WS credential acquisition — the engine's seam into
/// hermes-proto's `CallbackSource`. Token mode re-mints the SPA token per
/// generation (mobile `DashboardSessionTokenRefresher` parity) with the
/// stored token as the fallback; ticket mode mints `api/auth/ws-ticket` WITH
/// the stored session cookie (the shipped TicketSource cannot carry one —
/// T7 stores the cookie instead).
#[derive(Clone)]
pub(super) struct WireAuth {
    pub(super) endpoint: ServerEndpoint,
    pub(super) ticket: bool,
    pub(super) token: Option<String>,
    pub(super) cookie: Option<String>,
}

impl WireAuth {
    pub fn from_profile(profile: &ConnectionProfile, secrets: &ProfileSecrets) -> WireAuth {
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; the chat
            // engine still opens with a dead-endpoint credential path.
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        WireAuth {
            endpoint,
            ticket: profile.auth_mode == ProfileAuthMode::Ticket,
            token: secrets.token.clone(),
            cookie: secrets.session_cookie.clone(),
        }
    }

    /// Gateway file-URL context: the dashboard token in token mode only (a
    /// gated profile authenticates by cookie, which the file URL never carries).
    pub fn media(&self) -> MediaAuth {
        MediaAuth {
            endpoint: self.endpoint.clone(),
            token: if self.ticket {
                None
            } else {
                self.token.clone()
            },
        }
    }

    pub async fn acquire(&self) -> Result<Credential, CredentialError> {
        if self.ticket {
            let cookie = self.cookie.clone().filter(|c| !c.trim().is_empty());
            let Some(cookie) = cookie else {
                return Err(CredentialError::AuthExpired(
                    "gated profile has no session cookie — sign in again".into(),
                ));
            };
            let rest = RestClient::builder(self.endpoint.clone())
                .auth_mode(AuthMode::Basic {
                    username: String::new(),
                    password: String::new(),
                })
                .build()
                .map_err(|e| CredentialError::Rejected(e.to_string()))?;
            rest.set_session_cookie(Some(&cookie));
            // Gated ticket mint (mobile WsTransport.requestWsTicket): the
            // fresh cookie in the jar; classification mirrors mobile —
            // 401/403 terminal, 408/429/5xx + transport transient, else
            // rejected (no auto retry loop anywhere).
            let minted: WsTicket = rest
                .post_json("api/auth/ws-ticket", &json!({}))
                .await
                .map_err(credential_error_from_rest)?;
            if minted.ticket.trim().is_empty() {
                return Err(CredentialError::Rejected("blank ticket".into()));
            }
            return Ok(Credential {
                param: WsAuthParam::Ticket,
                value: minted.ticket,
            });
        }
        // Token mode: SPA re-mint first (loopback tokens regenerate per
        // server start), stored token as fallback.
        let mint = RestClient::builder(self.endpoint.clone())
            .build()
            .map_err(|e| CredentialError::Rejected(e.to_string()))?;
        match mint.refresh_spa_token().await {
            Ok(token) => Ok(Credential {
                param: WsAuthParam::Token,
                value: token,
            }),
            Err(_) => {
                let stored = self.token.clone().unwrap_or_default();
                if stored.trim().is_empty() {
                    return Err(CredentialError::AuthExpired(
                        "no session token available — connect again".into(),
                    ));
                }
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: stored,
                })
            }
        }
    }
}

/// The gated ws-ticket wire shape (T5's `WsTicketResponse` decode, local).
#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct WsTicket {
    #[serde(default)]
    pub(super) ticket: String,
    /// Kept for wire-shape parity; the mint re-runs per generation.
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) ttl_seconds: Option<i64>,
}

/// Q8: the desktop notice a gateway event may warrant. A completed turn
/// notifies with its reply; a failed turn with the error. Everything else
/// (streaming ticks, tool events, …) is not a notice.
pub(super) fn desktop_notice(
    event: &GatewayEvent,
    title: &str,
    session_key: &str,
) -> Option<crate::notify::Notice> {
    match event {
        GatewayEvent::MessageComplete { text, .. } => Some(crate::notify::Notice::TurnDone {
            session_key: session_key.to_owned(),
            title: title.to_owned(),
            text: text.clone(),
        }),
        GatewayEvent::GatewayError { message } => Some(crate::notify::Notice::TurnError {
            session_key: session_key.to_owned(),
            title: title.to_owned(),
            message: message
                .clone()
                .unwrap_or_else(|| "Unknown gateway error".into()),
        }),
        _ => None,
    }
}

/// Map a REST failure to the credential classification (mobile mapping).
pub(super) fn credential_error_from_rest(err: RestError) -> CredentialError {
    match &err {
        RestError::AuthExpired { .. } => CredentialError::AuthExpired(err.to_string()),
        RestError::Connection { .. } => CredentialError::Transient(err.to_string()),
        RestError::Http { code, .. } => {
            if *code == 401 || *code == 403 {
                CredentialError::AuthExpired(err.to_string())
            } else if *code == 408 || *code == 429 || *code >= 500 {
                CredentialError::Transient(err.to_string())
            } else {
                CredentialError::Rejected(err.to_string())
            }
        }
        _ => CredentialError::Rejected(err.to_string()),
    }
}
