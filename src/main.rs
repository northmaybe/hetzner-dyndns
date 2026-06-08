//! A minimal DynDNS server for the Hetzner Cloud DNS API.
//!
//! Exposes a single `GET /update?token=&ipv4=&ipv6=` endpoint (plus
//! `GET /health`) and writes the supplied address(es) into the configured
//! zone. Responses follow the dyndns2 protocol so routers such as the
//! AVM FRITZ!Box understand the result.

mod hetzner;

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use rand::RngExt;
use rand::distr::Alphanumeric;
use reqwest::Client;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use tracing::{error, info, trace, warn};
use tracing_subscriber::EnvFilter;

use hetzner::Outcome;

const PORT: u16 = 8080;
const TOKEN_LEN: usize = 32;

/// Runtime configuration, assembled once at startup from the environment.
struct Config {
    /// Hetzner zone name, used directly as the `{zone}` path segment.
    domain: String,
    /// Record names within the zone (`@` = apex).
    names: Vec<String>,
    /// TTL applied to created/updated records.
    ttl: u32,
    /// Required `/update` token, or `None` when the endpoint is open.
    endpoint_token: Option<String>,
    /// Shared HTTP client carrying the Hetzner `Authorization` header.
    client: Client,
}

#[tokio::main]
async fn main() {
    // Default to INFO; honour RUST_LOG when set (e.g. `RUST_LOG=debug`).
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let config = match load_config() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            error!("configuration error: {e}");
            std::process::exit(1);
        }
    };

    let app = Router::new()
        .route("/update", get(update))
        .route("/health", get(health))
        .with_state(config);

    let addr = std::net::SocketAddr::from(([0, 0, 0, 0], PORT));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| {
            error!("failed to bind {addr}: {e}");
            std::process::exit(1);
        });
    info!("listening on http://{addr}");
    if let Err(e) = axum::serve(listener, app).await {
        error!("server error: {e}");
        std::process::exit(1);
    }
}

/// Read and validate configuration from environment variables.
fn load_config() -> Result<Config, String> {
    let domain = required_var("DOMAIN")?;
    let api_token = required_var("HETZNER_API_TOKEN")?;

    let names: Vec<String> = std::env::var("NAMES")
        .unwrap_or_else(|_| "@".to_string())
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if names.is_empty() {
        return Err("NAMES resolved to an empty list".to_string());
    }

    let ttl: u32 = match std::env::var("TTL") {
        Ok(v) => v
            .trim()
            .parse()
            .map_err(|_| format!("TTL is not a valid number: {v:?}"))?,
        Err(_) => 300,
    };

    // TOKEN: unset = open endpoint; set-but-empty = generate & log; set = use as-is.
    let endpoint_token = match std::env::var("TOKEN") {
        Err(_) => {
            warn!("TOKEN not set: /update endpoint is open (no authentication)");
            None
        }
        Ok(v) if v.is_empty() => {
            let generated = generate_token();
            info!("TOKEN was empty; generated random endpoint token: {generated}");
            Some(generated)
        }
        Ok(v) => {
            info!("endpoint token configured from TOKEN");
            Some(v)
        }
    };

    let client = build_client(&api_token)?;

    info!(domain = %domain, names = ?names, ttl, "configuration loaded");
    Ok(Config {
        domain,
        names,
        ttl,
        endpoint_token,
        client,
    })
}

/// Fetch an environment variable that must be present and non-empty.
fn required_var(name: &str) -> Result<String, String> {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => Ok(v),
        _ => Err(format!("required environment variable {name} is not set")),
    }
}

/// Generate a random alphanumeric token.
fn generate_token() -> String {
    rand::rng()
        .sample_iter(&Alphanumeric)
        .take(TOKEN_LEN)
        .map(char::from)
        .collect()
}

/// Build the shared `reqwest::Client` with the Hetzner bearer token preset.
fn build_client(api_token: &str) -> Result<Client, String> {
    let mut headers = HeaderMap::new();
    let mut auth = HeaderValue::from_str(&format!("Bearer {api_token}"))
        .map_err(|_| "HETZNER_API_TOKEN contains invalid characters".to_string())?;
    auth.set_sensitive(true);
    headers.insert(AUTHORIZATION, auth);
    let client = Client::builder()
        .default_headers(headers)
        .build()
        .map_err(|e| e.to_string())?;
    info!("HTTP client for the Hetzner API initialized");
    Ok(client)
}

/// dyndns2 status keywords returned in the response body.
fn dyndns_response(status: StatusCode, body: impl Into<String>) -> impl IntoResponse {
    (status, body.into())
}

/// Handler for `GET /health`.
async fn health() -> &'static str {
    trace!("health check");
    "ok"
}

/// Handler for `GET /update`.
async fn update(
    State(config): State<Arc<Config>>,
    Query(params): Query<HashMap<String, String>>,
) -> axum::response::Response {
    info!(
        has_ipv4 = params.contains_key("ipv4"),
        has_ipv6 = params.contains_key("ipv6"),
        "received /update request"
    );

    // 1. Authentication.
    if let Some(expected) = &config.endpoint_token
        && params.get("token").map(String::as_str) != Some(expected.as_str())
    {
        warn!("rejected /update: missing or invalid token");
        return dyndns_response(StatusCode::UNAUTHORIZED, "badauth").into_response();
    }

    // 2. Parse the provided addresses; a present-but-invalid value is a hard error.
    let ipv4 = match parse_param::<Ipv4Addr>(&params, "ipv4") {
        Ok(v) => v,
        Err(()) => {
            warn!("rejected /update: ipv4 parameter is not a valid IPv4 address");
            return dyndns_response(StatusCode::OK, "dnserr").into_response();
        }
    };
    let ipv6 = match parse_param::<Ipv6Addr>(&params, "ipv6") {
        Ok(v) => v,
        Err(()) => {
            warn!("rejected /update: ipv6 parameter is not a valid IPv6 address");
            return dyndns_response(StatusCode::OK, "dnserr").into_response();
        }
    };

    // 3. Nothing to do.
    if ipv4.is_none() && ipv6.is_none() {
        info!("/update had no addresses; nothing to do");
        return dyndns_response(StatusCode::OK, "nochg").into_response();
    }

    // 4. Apply each provided family to every configured name.
    let mut changed = false;
    let mut applied: Vec<String> = Vec::new();

    if let Some(addr) = ipv4 {
        let value = addr.to_string();
        match apply_to_names(&config, "A", &value).await {
            Ok(c) => {
                changed |= c;
                applied.push(value);
            }
            Err(e) => return server_error(e),
        }
    }
    if let Some(addr) = ipv6 {
        let value = addr.to_string();
        match apply_to_names(&config, "AAAA", &value).await {
            Ok(c) => {
                changed |= c;
                applied.push(value);
            }
            Err(e) => return server_error(e),
        }
    }

    // 5. dyndns2 success response.
    let keyword = if changed { "good" } else { "nochg" };
    let addresses = applied.join(" ");
    info!(%keyword, %addresses, "/update completed");
    dyndns_response(StatusCode::OK, format!("{keyword} {addresses}")).into_response()
}

/// Upsert `value` for `rr_type` across every configured name.
/// Returns whether at least one record changed.
async fn apply_to_names(config: &Config, rr_type: &str, value: &str) -> Result<bool, String> {
    info!(%rr_type, %value, names = config.names.len(), "applying records");
    let mut changed = false;
    for name in &config.names {
        let outcome = hetzner::upsert_record(
            &config.client,
            &config.domain,
            name,
            rr_type,
            value,
            config.ttl,
        )
        .await?;
        if outcome == Outcome::Changed {
            changed = true;
        }
    }
    Ok(changed)
}

/// Log the upstream failure and return a dyndns2 `911` (retry later).
fn server_error(detail: String) -> axum::response::Response {
    error!("/update failed, returning 911: {detail}");
    dyndns_response(StatusCode::OK, "911").into_response()
}

/// Parse an optional, non-empty query parameter into `T`.
/// `Ok(None)` = absent/empty, `Err(())` = present but unparseable.
fn parse_param<T: std::str::FromStr>(
    params: &HashMap<String, String>,
    key: &str,
) -> Result<Option<T>, ()> {
    match params.get(key) {
        None => Ok(None),
        Some(v) if v.trim().is_empty() => Ok(None),
        Some(v) => v.trim().parse().map(Some).map_err(|_| ()),
    }
}
