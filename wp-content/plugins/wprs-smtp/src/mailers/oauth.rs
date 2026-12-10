//! OAuth 2.0 authorization-code flow and access-token refresh for the
//! Google (Gmail API) and Microsoft (Graph) mailers.

use super::api::{TIMEOUT, urlencode};
use crate::settings::{self, Settings};
use serde_json::Value as Json;
use wprs_sdk::{HostHttpRequest, HostHttpResponse, PluginHost};

/// Provider endpoints and scopes.
pub struct Provider {
    pub slug: &'static str,
    pub authorize_url: &'static str,
    pub token_url: &'static str,
    pub scope: &'static str,
    pub profile_url: &'static str,
}

pub const GOOGLE: Provider = Provider {
    slug: "gmail",
    authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    scope: "https://www.googleapis.com/auth/gmail.send https://www.googleapis.com/auth/userinfo.email",
    profile_url: "https://gmail.googleapis.com/gmail/v1/users/me/profile",
};

pub const MICROSOFT: Provider = Provider {
    slug: "outlook",
    authorize_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scope: "offline_access https://graph.microsoft.com/Mail.Send https://graph.microsoft.com/User.Read",
    profile_url: "https://graph.microsoft.com/v1.0/me",
};

/// Provider for a mailer slug.
pub fn provider(slug: &str) -> Option<&'static Provider> {
    match slug {
        "gmail" => Some(&GOOGLE),
        "outlook" => Some(&MICROSOFT),
        _ => None,
    }
}

/// The redirect URI registered with the provider (the settings screen).
pub fn redirect_uri<C: PluginHost>(cx: &mut C) -> String {
    cx.host_admin_url("admin.php?page=wp-mail-smtp&tab=auth")
}

/// Consent screen URL. `state` carries `<slug>:<nonce>`.
pub fn authorize_url(p: &Provider, client_id: &str, redirect_uri: &str, state: &str) -> String {
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
        p.authorize_url,
        urlencode(client_id),
        urlencode(redirect_uri),
        urlencode(p.scope),
        urlencode(state),
    );
    if p.slug == "gmail" {
        url.push_str("&access_type=offline&prompt=consent&include_granted_scopes=true");
    } else {
        url.push_str("&response_mode=query&prompt=select_account");
    }
    url
}

/// Grant used at the token endpoint.
pub enum Grant<'a> {
    Code {
        code: &'a str,
        redirect_uri: &'a str,
    },
    Refresh {
        refresh_token: &'a str,
    },
}

/// Token endpoint request.
pub fn token_request(
    p: &Provider,
    client_id: &str,
    client_secret: &str,
    grant: Grant<'_>,
) -> HostHttpRequest {
    let mut pairs = vec![
        ("client_id".to_owned(), client_id.to_owned()),
        ("client_secret".to_owned(), client_secret.to_owned()),
    ];
    match grant {
        Grant::Code { code, redirect_uri } => {
            pairs.push(("grant_type".into(), "authorization_code".into()));
            pairs.push(("code".into(), code.into()));
            pairs.push(("redirect_uri".into(), redirect_uri.into()));
        }
        Grant::Refresh { refresh_token } => {
            pairs.push(("grant_type".into(), "refresh_token".into()));
            pairs.push(("refresh_token".into(), refresh_token.into()));
        }
    }
    if p.slug == "outlook" {
        pairs.push(("scope".into(), p.scope.into()));
    }
    let body = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
        .collect::<Vec<_>>()
        .join("&");
    HostHttpRequest {
        method: "POST".into(),
        url: p.token_url.into(),
        headers: vec![
            (
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("Accept".into(), "application/json".into()),
        ],
        body: body.into_bytes(),
        timeout: TIMEOUT,
    }
}

/// Tokens returned by the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: i64,
}

/// Parse a token endpoint response.
pub fn parse_token_response(response: &HostHttpResponse) -> Result<TokenSet, String> {
    let json: Json = serde_json::from_slice(&response.body).unwrap_or(Json::Null);
    if !(200..300).contains(&response.status) || json.get("access_token").is_none() {
        let err = json.get("error").and_then(Json::as_str).unwrap_or("error");
        let desc = json
            .get("error_description")
            .and_then(Json::as_str)
            .unwrap_or("the token endpoint rejected the request");
        return Err(format!("OAuth {err} (HTTP {}): {desc}", response.status));
    }
    Ok(TokenSet {
        access_token: json["access_token"].as_str().unwrap_or_default().to_owned(),
        refresh_token: json
            .get("refresh_token")
            .and_then(Json::as_str)
            .map(str::to_owned),
        expires_in: json
            .get("expires_in")
            .and_then(Json::as_i64)
            .unwrap_or(3600),
    })
}

fn store_tokens<C: PluginHost>(cx: &mut C, slug: &str, tokens: &TokenSet) -> Result<(), String> {
    let mut stored = settings::load_stored(cx);
    let now = cx.host_now();
    stored.set(
        slug,
        "access_token",
        Json::String(tokens.access_token.clone()),
    );
    if let Some(refresh) = &tokens.refresh_token {
        stored.set(slug, "refresh_token", Json::String(refresh.clone()));
    }
    stored.set(
        slug,
        "expires_at",
        Json::from(now + tokens.expires_in.max(60)),
    );
    settings::save(cx, &stored)
}

/// Exchange an authorization `code` from the consent redirect and store the
/// tokens plus the connected account's address.
pub fn connect<C: PluginHost>(cx: &mut C, slug: &str, code: &str) -> Result<String, String> {
    let p = provider(slug).ok_or("unknown OAuth provider")?;
    let current = settings::load(cx);
    let client_id = current.str(slug, "client_id");
    let client_secret = settings::secret(cx, &current, slug, "client_secret");
    if client_id.is_empty() || client_secret.is_empty() {
        return Err("Save the client ID and secret before connecting.".into());
    }
    let redirect = redirect_uri(cx);
    let response = cx.host_http_request(&token_request(
        p,
        &client_id,
        &client_secret,
        Grant::Code {
            code,
            redirect_uri: &redirect,
        },
    ))?;
    let tokens = parse_token_response(&response)?;
    store_tokens(cx, slug, &tokens)?;
    let email = fetch_profile_email(cx, p, &tokens.access_token).unwrap_or_default();
    let mut stored = settings::load_stored(cx);
    stored.set(slug, "user_email", Json::String(email.clone()));
    settings::save(cx, &stored)?;
    Ok(email)
}

fn fetch_profile_email<C: PluginHost>(
    cx: &mut C,
    p: &Provider,
    access_token: &str,
) -> Result<String, String> {
    let response = cx.host_http_request(&HostHttpRequest {
        method: "GET".into(),
        url: p.profile_url.into(),
        headers: vec![("Authorization".into(), format!("Bearer {access_token}"))],
        body: Vec::new(),
        timeout: TIMEOUT,
    })?;
    let json: Json = serde_json::from_slice(&response.body).unwrap_or(Json::Null);
    Ok(["emailAddress", "mail", "userPrincipalName"]
        .iter()
        .find_map(|k| json.get(*k).and_then(Json::as_str))
        .unwrap_or_default()
        .to_owned())
}

/// Remove stored tokens (Remove OAuth Connection).
pub fn disconnect<C: PluginHost>(cx: &mut C, slug: &str) -> Result<(), String> {
    let mut stored = settings::load_stored(cx);
    for key in ["access_token", "refresh_token", "user_email"] {
        stored.set(slug, key, Json::String(String::new()));
    }
    stored.set(slug, "expires_at", Json::from(0));
    settings::save(cx, &stored)
}

/// A valid access token, refreshing (and persisting) it when expired.
pub fn access_token<C: PluginHost>(
    cx: &mut C,
    current: &Settings,
    slug: &str,
    log: &mut Vec<String>,
) -> Result<String, String> {
    let p = provider(slug).ok_or("unknown OAuth provider")?;
    let now = cx.host_now();
    let token = settings::secret(cx, current, slug, "access_token");
    if !token.is_empty() && current.int(slug, "expires_at") > now + 60 {
        return Ok(token);
    }
    let refresh = settings::secret(cx, current, slug, "refresh_token");
    if refresh.is_empty() {
        return Err(format!(
            "{} is not connected. Authorize the plugin from the Settings screen.",
            super::defs::mailer_title(slug)
        ));
    }
    log.push("Access token expired; refreshing OAuth token.".into());
    let client_id = current.str(slug, "client_id");
    let client_secret = settings::secret(cx, current, slug, "client_secret");
    let response = cx.host_http_request(&token_request(
        p,
        &client_id,
        &client_secret,
        Grant::Refresh {
            refresh_token: &refresh,
        },
    ))?;
    let tokens = parse_token_response(&response)?;
    store_tokens(cx, slug, &tokens)?;
    Ok(tokens.access_token)
}
