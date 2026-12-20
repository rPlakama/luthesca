//! CSRF acquisition, sync, and write-with-single-CSRF-retry helpers for `AccountSession`.

use serde::Deserialize;

use crate::client::Response;
use crate::consts;
use crate::crypto::SecretString;
use crate::error::{Ao3Error, Result};
use crate::parser::parse::{SpaceMode, csrf_token_from_html, percent_encode};

use super::AccountSession;

#[derive(Deserialize)]
struct TokenDispenser {
    token: String,
}

/// Parses AO3's `GET /token_dispenser.json` response body into a non-empty CSRF token.
pub(super) fn parse_token_dispenser_body(body: &str) -> Option<String> {
    let parsed: TokenDispenser = serde_json::from_str(body).ok()?;
    let trimmed = parsed.token.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Detects AO3's `ApplicationController#display_auth_error` JSON/JS CSRF error:
/// HTTP 422 with `{"errors": {"auth_error": "..."}}`.
pub(crate) fn is_json_auth_error(response: &Response) -> bool {
    if response.status != 422 {
        return false;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&response.body) else {
        return false;
    };
    val.get("errors")
        .and_then(|errors| errors.get("auth_error"))
        .is_some()
}

#[derive(Clone, Copy)]
enum WriteMethod {
    Post,
    Patch,
    Put,
    Delete,
}

impl AccountSession {
    pub fn sync_csrf_from_response(&mut self, response: &Response) {
        if response.jar_changed {
            self.csrf = None;
        }
        if response.status == 200
            && !self.ao3_username.is_empty()
            && self.client.jar().is_complete()
            && let Some(token) = csrf_token_from_html(&response.body)
        {
            self.csrf = Some(SecretString::new(token));
        }
    }

    pub async fn post_write(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        self.send_write_with_csrf_retry(WriteMethod::Post, path, fields)
            .await
    }

    pub async fn patch_write(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        self.send_write_with_csrf_retry(WriteMethod::Patch, path, fields)
            .await
    }

    pub async fn put_write(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        self.send_write_with_csrf_retry(WriteMethod::Put, path, fields)
            .await
    }

    pub async fn delete_write(&mut self, path: &str) -> Result<Response> {
        self.send_write_with_csrf_retry(WriteMethod::Delete, path, &[])
            .await
    }

    async fn send_write_with_csrf_retry(
        &mut self,
        method: WriteMethod,
        path: &str,
        fields: &[(&str, &str)],
    ) -> Result<Response> {
        let token = self.ensure_csrf_token().await?;
        let response = self.send_write_once(method, path, fields, &token).await?;
        let is_csrf_rejected = (response.is_redirect()
            && response.location_contains("/auth_error"))
            || is_json_auth_error(&response);
        if is_csrf_rejected {
            self.csrf = None;
            let refreshed = match self.fetch_csrf().await {
                Ok(()) => true,
                Err(Ao3Error::LoggedOut | Ao3Error::SessionIncomplete)
                    if self.can_auto_refresh() =>
                {
                    self.refresh_token().await.is_ok()
                }
                Err(_) => false,
            };
            if refreshed && let Ok(fresh) = self.csrf_token().map(str::to_string) {
                return self.send_write_once(method, path, fields, &fresh).await;
            }
        } else if response.is_redirect()
            && (response.location_contains("/users/login")
                || response.location_contains("/lost_cookie"))
            && self.can_auto_refresh()
            && self.refresh_token().await.is_ok()
            && let Ok(fresh) = self.csrf_token().map(str::to_string)
        {
            return self.send_write_once(method, path, fields, &fresh).await;
        }
        Ok(response)
    }

    async fn send_write_once(
        &mut self,
        method: WriteMethod,
        path: &str,
        fields: &[(&str, &str)],
        token: &str,
    ) -> Result<Response> {
        match method {
            WriteMethod::Post => {
                let mut all: Vec<(&str, &str)> = fields.to_vec();
                all.push(("authenticity_token", token));
                self.client.post_form(path, &all).await
            }
            WriteMethod::Patch => {
                let mut all: Vec<(&str, &str)> = fields.to_vec();
                all.push(("authenticity_token", token));
                self.client.patch_form(path, &all).await
            }
            WriteMethod::Put => {
                let mut all: Vec<(&str, &str)> = fields.to_vec();
                all.push(("authenticity_token", token));
                self.client.put_form(path, &all).await
            }
            WriteMethod::Delete => self.client.delete_with_csrf(path, token).await,
        }
    }

    async fn ensure_csrf_token(&mut self) -> Result<String> {
        if self.csrf.is_none() {
            self.fetch_csrf().await?;
        }
        self.csrf_token().map(str::to_string)
    }

    pub(super) async fn fetch_csrf(&mut self) -> Result<()> {
        let response = match self
            .client
            .get_with_timeout(consts::TOKEN_PATH, consts::TOKEN_TIMEOUT)
            .await
        {
            Ok(resp) => resp,
            Err(err) => {
                if self.try_csrf_from_html().await {
                    return Ok(());
                }
                return Err(err);
            }
        };
        if response.jar_changed {
            self.csrf = None;
        }
        match response.status {
            200 => {
                let Some(token) = parse_token_dispenser_body(&response.body) else {
                    return Err(Ao3Error::UpstreamChanged(
                        "token dispenser did not return a valid token JSON".into(),
                    ));
                };
                self.csrf = Some(SecretString::new(token));
                Ok(())
            }
            302 | 303 => {
                if self.try_csrf_from_html().await {
                    return Ok(());
                }
                if response.location_contains("/lost_cookie") {
                    return Err(Ao3Error::SessionIncomplete);
                }
                Err(Ao3Error::LoggedOut)
            }
            status @ (403 | 404 | 429 | 503) => {
                if self.try_csrf_from_html().await {
                    return Ok(());
                }
                match status {
                    429 => Err(Ao3Error::RateLimited {
                        retry_after: response.retry_after,
                    }),
                    403 | 503 => Err(Ao3Error::BlockedByEdge { status }),
                    _ => Err(Ao3Error::UpstreamChanged(format!(
                        "token dispenser returned HTTP {status}"
                    ))),
                }
            }
            status => Err(Ao3Error::UpstreamChanged(format!(
                "token dispenser returned HTTP {status}"
            ))),
        }
    }

    async fn try_csrf_from_html(&mut self) -> bool {
        if self.ao3_username.is_empty() {
            return false;
        }
        let path = format!(
            "/users/{}/subscriptions",
            percent_encode(&self.ao3_username, SpaceMode::Percent20)
        );
        let Ok(response) = self
            .client
            .get_with_timeout(&path, consts::TOKEN_TIMEOUT)
            .await
        else {
            return false;
        };
        if response.status != 200 {
            return false;
        }
        let Some(token) = csrf_token_from_html(&response.body) else {
            return false;
        };
        self.csrf = Some(SecretString::new(token));
        true
    }
}
