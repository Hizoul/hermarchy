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
    /// Card t_30973a07: the silent renewal settled (`Err` = fixed reason).
    Renewed {
        generation: u64,
        result: Result<(), String>,
    },
    /// --chatsmoke canned fixture events (generation-free; the forwarder
    /// feeds THEM through the same inbox so the reducer stays serial).
    Fixture(GatewayEvent),
}

/// Where a silent renewal persists the fresh secrets (card t_30973a07): the
/// profile store, the profile it belongs to, and the keyring the gated
/// password lives in.
#[derive(Clone)]
pub(super) struct RenewCtx {
    store: ProfileStore,
    profile: ConnectionProfile,
    vault: Arc<dyn hermes_store::PasswordVault>,
}

/// Fixed, secret-free renewal failure reasons (never a token, cookie or
/// password, and never the server's body).
const RENEW_UNAVAILABLE: &str = "no saved sign-in to renew";
const RENEW_NEEDS_PROMPT: &str = "the saved password is not available";
const RENEW_REJECTED: &str = "the saved sign-in was rejected";
const RENEW_FAILED: &str = "could not renew the sign-in";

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
    /// The live token / session cookie. A renewal swaps them in place, so the
    /// next acquire (the reconnect after a renewal) uses the fresh values.
    secrets: Arc<Mutex<ProfileSecrets>>,
    /// Renewal persistence; `None` = renewal unavailable (test seams).
    renew: Option<RenewCtx>,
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
            secrets: Arc::new(Mutex::new(secrets.clone())),
            renew: None,
        }
    }

    /// Enable the silent renewal for the saved profile (production wiring).
    pub fn with_renewal(mut self, store: ProfileStore, profile: ConnectionProfile) -> WireAuth {
        self.renew = Some(RenewCtx {
            store,
            profile,
            vault: Arc::new(hermes_store::SecretServiceVault),
        });
        self
    }

    fn secrets(&self) -> std::sync::MutexGuard<'_, ProfileSecrets> {
        self.secrets.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Gateway file-URL context: the dashboard token in token mode only (a
    /// gated profile authenticates by cookie, which the file URL never carries).
    pub fn media(&self) -> MediaAuth {
        MediaAuth {
            endpoint: self.endpoint.clone(),
            token: if self.ticket {
                None
            } else {
                self.secrets().token.clone()
            },
        }
    }

    /// The renewal seam the engine calls after a mid-session auth failure.
    pub fn renewer(&self) -> Renewer {
        let auth = self.clone();
        Arc::new(
            move || -> futures_util::future::BoxFuture<'static, Result<(), String>> {
                let auth = auth.clone();
                Box::pin(async move { auth.renew().await })
            },
        )
    }

    /// One silent renewal (card t_30973a07). Token mode: SPA re-mint. Gated
    /// mode: sign in again with the keyring password, no prompt. The fresh
    /// secrets are persisted and swapped in for the next acquire.
    pub async fn renew(&self) -> Result<(), String> {
        let Some(ctx) = self.renew.clone() else {
            return Err(RENEW_UNAVAILABLE.into());
        };
        if self.ticket {
            self.renew_gated(&ctx).await
        } else {
            self.renew_token(&ctx).await
        }
    }

    async fn renew_token(&self, ctx: &RenewCtx) -> Result<(), String> {
        let mint = RestClient::builder(self.endpoint.clone())
            .build()
            .map_err(|_| RENEW_FAILED.to_owned())?;
        let token = mint
            .refresh_spa_token()
            .await
            .map_err(|_| RENEW_FAILED.to_owned())?;
        if token.trim().is_empty() {
            return Err(RENEW_FAILED.into());
        }
        self.store_renewed(
            ctx,
            ProfileSecrets::from_auth(ProfileAuthMode::Token, Some(token), None),
        )
    }

    async fn renew_gated(&self, ctx: &RenewCtx) -> Result<(), String> {
        let profile = &ctx.profile;
        if profile.reprompt_on_expiry {
            return Err(RENEW_NEEDS_PROMPT.into());
        }
        let username = profile
            .username
            .clone()
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| RENEW_NEEDS_PROMPT.to_owned())?;
        let password = match ctx.vault.load(profile.id.clone()).await {
            Ok(Some(password)) if !password.is_empty() => password,
            _ => return Err(RENEW_NEEDS_PROMPT.into()),
        };
        let client = RestClient::builder(self.endpoint.clone())
            .auth_mode(AuthMode::Basic {
                username: username.clone(),
                password: password.clone(),
            })
            .build()
            .map_err(|_| RENEW_FAILED.to_owned())?;
        let login = client.login_basic(&username, &password, None).await;
        drop(password);
        login.map_err(|_| RENEW_REJECTED.to_owned())?;
        let cookie = client
            .session_cookie()
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| RENEW_FAILED.to_owned())?;
        self.store_renewed(
            ctx,
            ProfileSecrets::from_auth(ProfileAuthMode::Ticket, None, Some(cookie)),
        )
    }

    /// Persist the renewed secrets, then swap them in for the next acquire.
    fn store_renewed(&self, ctx: &RenewCtx, secrets: ProfileSecrets) -> Result<(), String> {
        ctx.store
            .upsert(ctx.profile.clone(), Some(secrets.clone()))
            .map_err(|_| RENEW_FAILED.to_owned())?;
        *self.secrets() = secrets;
        Ok(())
    }

    pub async fn acquire(&self) -> Result<Credential, CredentialError> {
        if self.ticket {
            let cookie = self
                .secrets()
                .session_cookie
                .clone()
                .filter(|c| !c.trim().is_empty());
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
                let stored = self.secrets().token.clone().unwrap_or_default();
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
