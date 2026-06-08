//! Thin client over the Hetzner Cloud DNS RRSet endpoints.
//!
//! Base URL: `https://api.hetzner.cloud/v1`, authenticated with
//! `Authorization: Bearer <token>` (set as a default header on the shared
//! `reqwest::Client`). DNS records are managed as RRSets keyed by
//! `(name, type)`; the zone is addressed directly by its name.

use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tracing::{error, info};

const API_BASE: &str = "https://api.hetzner.cloud/v1";

/// Outcome of applying a single record value to one RRSet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The RRSet was created or its records were modified.
    Changed,
    /// The RRSet already held exactly the requested value; nothing was sent.
    Unchanged,
}

/// A single resource record within an RRSet.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
    value: String,
}

/// An RRSet payload, used both for reading and for create/update bodies.
#[derive(Debug, Serialize, Deserialize)]
struct Rrset {
    name: String,
    #[serde(rename = "type")]
    rr_type: String,
    ttl: u32,
    records: Vec<Record>,
}

/// Body returned by `GET /zones/{zone}/rrsets/{name}/{type}`.
#[derive(Debug, Deserialize)]
struct GetRrsetResponse {
    rrset: Rrset,
}

/// Body for `POST /zones/{zone}/rrsets`.
#[derive(Debug, Serialize)]
struct CreateRrsetBody {
    name: String,
    #[serde(rename = "type")]
    rr_type: String,
    ttl: u32,
    records: Vec<Record>,
}

/// Body for `PUT /zones/{zone}/rrsets/{name}/{type}`.
#[derive(Debug, Serialize)]
struct UpdateRrsetBody {
    ttl: u32,
    records: Vec<Record>,
}

/// Create the RRSet if it does not exist, otherwise update it to hold exactly
/// `value`. Returns whether anything changed so the caller can build a
/// dyndns2 `good`/`nochg` response.
pub async fn upsert_record(
    client: &Client,
    zone: &str,
    name: &str,
    rr_type: &str,
    value: &str,
    ttl: u32,
) -> Result<Outcome, String> {
    match get_rrset(client, zone, name, rr_type).await? {
        Some(existing) => {
            if records_match(&existing, value) {
                info!(%zone, %name, %rr_type, %value, "record already up to date");
                Ok(Outcome::Unchanged)
            } else {
                update_rrset(client, zone, name, rr_type, value, ttl).await?;
                Ok(Outcome::Changed)
            }
        }
        None => {
            create_rrset(client, zone, name, rr_type, value, ttl).await?;
            Ok(Outcome::Changed)
        }
    }
}

/// True when the RRSet holds exactly one record equal to `value`.
fn records_match(rrset: &Rrset, value: &str) -> bool {
    rrset.records.len() == 1 && rrset.records[0].value == value
}

/// `GET /zones/{zone}/rrsets/{name}/{type}` — `Ok(None)` on 404.
async fn get_rrset(
    client: &Client,
    zone: &str,
    name: &str,
    rr_type: &str,
) -> Result<Option<Rrset>, String> {
    let url = format!("{API_BASE}/zones/{zone}/rrsets/{name}/{rr_type}");
    let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;

    match resp.status() {
        StatusCode::OK => {
            let body: GetRrsetResponse = resp.json().await.map_err(|e| e.to_string())?;
            info!(%zone, %name, %rr_type, "fetched existing RRSet");
            Ok(Some(body.rrset))
        }
        StatusCode::NOT_FOUND => {
            info!(%zone, %name, %rr_type, "RRSet does not exist yet");
            Ok(None)
        }
        status => {
            let detail = error_detail(status, resp).await;
            error!(%zone, %name, %rr_type, "failed to fetch RRSet: {detail}");
            Err(detail)
        }
    }
}

/// `POST /zones/{zone}/rrsets`.
async fn create_rrset(
    client: &Client,
    zone: &str,
    name: &str,
    rr_type: &str,
    value: &str,
    ttl: u32,
) -> Result<(), String> {
    let url = format!("{API_BASE}/zones/{zone}/rrsets");
    let body = CreateRrsetBody {
        name: name.to_string(),
        rr_type: rr_type.to_string(),
        ttl,
        records: vec![Record {
            value: value.to_string(),
        }],
    };
    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let status = resp.status();
    if status.is_success() {
        info!(%zone, %name, %rr_type, %value, ttl, "created RRSet");
        Ok(())
    } else {
        let detail = error_detail(status, resp).await;
        error!(%zone, %name, %rr_type, "failed to create RRSet: {detail}");
        Err(detail)
    }
}

/// `PUT /zones/{zone}/rrsets/{name}/{type}`.
async fn update_rrset(
    client: &Client,
    zone: &str,
    name: &str,
    rr_type: &str,
    value: &str,
    ttl: u32,
) -> Result<(), String> {
    let url = format!("{API_BASE}/zones/{zone}/rrsets/{name}/{rr_type}");
    let body = UpdateRrsetBody {
        ttl,
        records: vec![Record {
            value: value.to_string(),
        }],
    };
    let resp = client
        .put(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let status = resp.status();
    if status.is_success() {
        info!(%zone, %name, %rr_type, %value, ttl, "updated RRSet");
        Ok(())
    } else {
        let detail = error_detail(status, resp).await;
        error!(%zone, %name, %rr_type, "failed to update RRSet: {detail}");
        Err(detail)
    }
}

/// Build an error string including the HTTP status and any response body.
async fn error_detail(status: StatusCode, resp: reqwest::Response) -> String {
    let body = resp.text().await.unwrap_or_default();
    format!("hetzner API returned {status}: {body}")
}
