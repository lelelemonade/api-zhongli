//! Passkey-gated free-tier usage snapshot (Azure + Cloudflare).

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use wasm_bindgen::JsValue;
use worker::*;

const BINDING: &str = "LanguagesDB";
const GRAPHQL_URL: &str = "https://api.cloudflare.com/client/v4/graphql";

const AZURE_TRANSLATOR_CHARS_MONTH: u64 = 2_000_000;
const WORKERS_AI_NEURONS_DAY: u64 = 10_000;
const WORKERS_REQUESTS_DAY: u64 = 100_000;
const R2_STORAGE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const R2_CLASS_A_MONTH: u64 = 1_000_000;
const R2_CLASS_B_MONTH: u64 = 10_000_000;
/// Workers Free D1 daily caps (reset 00:00 UTC).
const D1_ROWS_READ_DAY: u64 = 5_000_000;
const D1_ROWS_WRITTEN_DAY: u64 = 100_000;
/// `zhongli-languages` — keep in sync with wrangler.toml `database_id`.
const D1_DATABASE_ID: &str = "f04fba32-cf32-4bb1-b78d-be3724cd3c35";

const METER_AZURE_TRANSLATOR_CHARS: &str = "azure_translator_chars";

#[derive(Debug, Serialize)]
pub struct UsageMeter {
    pub id: String,
    pub provider: String,
    pub label: String,
    pub used: Option<u64>,
    pub limit: u64,
    pub unit: String,
    pub period: String,
    pub period_key: String,
    pub source: String,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct UsageResponse {
    pub as_of: String,
    pub meters: Vec<UsageMeter>,
}

#[derive(Debug, Deserialize)]
struct MeterRow {
    value: i64,
}

fn db(env: &Env) -> Result<D1Database> {
    env.d1(BINDING)
}

fn now_secs() -> i64 {
    Timestamp::now().as_second()
}

fn utc_month_key() -> String {
    let ts = Timestamp::now();
    // RFC3339 → take YYYY-MM
    let s = ts.to_string();
    s.chars().take(7).collect()
}

fn utc_day_key() -> String {
    let s = Timestamp::now().to_string();
    s.chars().take(10).collect()
}

fn month_start_iso() -> String {
    format!("{}-01T00:00:00Z", utc_month_key())
}

fn day_start_iso() -> String {
    format!("{}T00:00:00Z", utc_day_key())
}

fn now_iso() -> String {
    Timestamp::now().to_string()
}

/// Record billed Azure Translator characters (cache misses only).
pub async fn record_azure_chars(env: &Env, chars: u64) {
    if chars == 0 {
        return;
    }
    let Ok(database) = db(env) else {
        return;
    };
    let period = utc_month_key();
    let now = now_secs() as f64;
    let Ok(stmt) = database
        .prepare(
            "INSERT INTO usage_meters (meter, period, value, updated_at)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(meter, period) DO UPDATE SET
               value = value + excluded.value,
               updated_at = excluded.updated_at",
        )
        .bind(&[
            JsValue::from_str(METER_AZURE_TRANSLATOR_CHARS),
            JsValue::from_str(&period),
            JsValue::from_f64(chars as f64),
            JsValue::from_f64(now),
        ])
    else {
        return;
    };
    let _ = stmt.run().await;
}

async fn read_meter(env: &Env, meter: &str, period: &str) -> Option<u64> {
    let database = db(env).ok()?;
    let row = database
        .prepare("SELECT value FROM usage_meters WHERE meter = ? AND period = ?")
        .bind(&[JsValue::from_str(meter), JsValue::from_str(period)])
        .ok()?
        .first::<MeterRow>(None)
        .await
        .ok()
        .flatten()?;
    Some(row.value.max(0) as u64)
}

async fn cf_graphql(env: &Env, query: &str, variables: Value) -> Option<Value> {
    let token = env.secret("CLOUDFLARE_API_TOKEN").ok()?.to_string();
    let headers = Headers::new();
    headers
        .set("Authorization", &format!("Bearer {token}"))
        .ok()?;
    headers.set("Content-Type", "application/json").ok()?;
    headers.set("Accept", "application/json").ok()?;
    let body = json!({ "query": query, "variables": variables });
    let request = Request::new_with_init(
        GRAPHQL_URL,
        RequestInit::new()
            .with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(JsValue::from_str(
                &serde_json::to_string(&body).ok()?,
            ))),
    )
    .ok()?;
    let mut resp = Fetch::Request(request).send().await.ok()?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        console_error!("usage graphql HTTP {}", resp.status_code());
        return None;
    }
    let parsed: Value = resp.json().await.ok()?;
    if parsed.get("errors").and_then(|e| e.as_array()).is_some_and(|a| !a.is_empty()) {
        console_error!(
            "usage graphql errors: {}",
            parsed["errors"]
                .to_string()
                .chars()
                .take(400)
                .collect::<String>()
        );
        return None;
    }
    Some(parsed)
}

fn account_id(env: &Env) -> Option<String> {
    env.secret("CLOUDFLARE_ACCOUNT_ID")
        .ok()
        .map(|v| v.to_string())
        .or_else(|| env.var("CLOUDFLARE_ACCOUNT_ID").ok().map(|v| v.to_string()))
}

async fn workers_ai_neurons_today(env: &Env) -> Option<u64> {
    let account = account_id(env)?;
    let day = utc_day_key();
    let query = r#"
      query($a: String!, $d: Date!) {
        viewer {
          accounts(filter: { accountTag: $a }) {
            aiInferenceAdaptiveGroups(limit: 100, filter: { date: $d }) {
              sum { totalNeurons }
            }
          }
        }
      }
    "#;
    let data = cf_graphql(env, query, json!({ "a": account, "d": day })).await?;
    let groups = data
        .pointer("/data/viewer/accounts/0/aiInferenceAdaptiveGroups")?
        .as_array()?;
    let mut total = 0.0_f64;
    for g in groups {
        if let Some(n) = g.pointer("/sum/totalNeurons").and_then(|v| v.as_f64()) {
            total += n;
        }
    }
    Some(total.max(0.0).round() as u64)
}

async fn workers_requests_today(env: &Env) -> Option<u64> {
    let account = account_id(env)?;
    let start = day_start_iso();
    let end = now_iso();
    let query = r#"
      query($a: String!, $start: Time!, $end: Time!) {
        viewer {
          accounts(filter: { accountTag: $a }) {
            workersInvocationsAdaptive(
              limit: 100
              filter: {
                scriptName: "api-zhongli"
                datetime_geq: $start
                datetime_leq: $end
              }
            ) {
              sum { requests }
            }
          }
        }
      }
    "#;
    let data = cf_graphql(
        env,
        query,
        json!({ "a": account, "start": start, "end": end }),
    )
    .await?;
    let groups = data
        .pointer("/data/viewer/accounts/0/workersInvocationsAdaptive")?
        .as_array()?;
    let mut total = 0u64;
    for g in groups {
        if let Some(n) = g.pointer("/sum/requests").and_then(|v| v.as_u64()) {
            total = total.saturating_add(n);
        } else if let Some(n) = g.pointer("/sum/requests").and_then(|v| v.as_f64()) {
            total = total.saturating_add(n.max(0.0) as u64);
        }
    }
    Some(total)
}

async fn r2_storage_bytes(env: &Env) -> Option<u64> {
    let account = account_id(env)?;
    let bucket = env
        .var("R2_BUCKET")
        .ok()
        .map(|v| v.to_string())
        .unwrap_or_else(|| "storage-zhongli".into());
    let start = month_start_iso();
    let end = now_iso();
    let query = r#"
      query($a: String!, $start: Time!, $end: Time!, $bucket: String) {
        viewer {
          accounts(filter: { accountTag: $a }) {
            r2StorageAdaptiveGroups(
              limit: 1
              filter: {
                datetime_geq: $start
                datetime_leq: $end
                bucketName: $bucket
              }
              orderBy: [datetime_DESC]
            ) {
              max { payloadSize }
              dimensions { datetime }
            }
          }
        }
      }
    "#;
    let data = cf_graphql(
        env,
        query,
        json!({ "a": account, "start": start, "end": end, "bucket": bucket }),
    )
    .await?;
    let groups = data
        .pointer("/data/viewer/accounts/0/r2StorageAdaptiveGroups")?
        .as_array()?;
    let first = groups.first()?;
    first
        .pointer("/max/payloadSize")
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n.max(0.0) as u64)))
}

async fn d1_rows_today(env: &Env) -> Option<(u64, u64)> {
    let account = account_id(env)?;
    let day = utc_day_key();
    let database_id = env
        .var("D1_DATABASE_ID")
        .ok()
        .map(|v| v.to_string())
        .unwrap_or_else(|| D1_DATABASE_ID.into());
    let query = r#"
      query($a: String!, $d: Date!, $db: String!) {
        viewer {
          accounts(filter: { accountTag: $a }) {
            d1AnalyticsAdaptiveGroups(
              limit: 100
              filter: { date: $d, databaseId: $db }
            ) {
              sum { rowsRead rowsWritten }
            }
          }
        }
      }
    "#;
    let data = cf_graphql(
        env,
        query,
        json!({ "a": account, "d": day, "db": database_id }),
    )
    .await?;
    let groups = data
        .pointer("/data/viewer/accounts/0/d1AnalyticsAdaptiveGroups")?
        .as_array()?;
    let mut reads = 0u64;
    let mut writes = 0u64;
    for g in groups {
        let read = g
            .pointer("/sum/rowsRead")
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n.max(0.0) as u64)))
            .unwrap_or(0);
        let write = g
            .pointer("/sum/rowsWritten")
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|n| n.max(0.0) as u64)))
            .unwrap_or(0);
        reads = reads.saturating_add(read);
        writes = writes.saturating_add(write);
    }
    Some((reads, writes))
}

async fn r2_ops_month(env: &Env) -> Option<(u64, u64)> {
    let account = account_id(env)?;
    let bucket = env
        .var("R2_BUCKET")
        .ok()
        .map(|v| v.to_string())
        .unwrap_or_else(|| "storage-zhongli".into());
    let start = month_start_iso();
    let end = now_iso();
    let query = r#"
      query($a: String!, $start: Time!, $end: Time!, $bucket: String) {
        viewer {
          accounts(filter: { accountTag: $a }) {
            r2OperationsAdaptiveGroups(
              limit: 100
              filter: {
                datetime_geq: $start
                datetime_leq: $end
                bucketName: $bucket
              }
            ) {
              sum { requests }
              dimensions { actionType }
            }
          }
        }
      }
    "#;
    let data = cf_graphql(
        env,
        query,
        json!({ "a": account, "start": start, "end": end, "bucket": bucket }),
    )
    .await?;
    let groups = data
        .pointer("/data/viewer/accounts/0/r2OperationsAdaptiveGroups")?
        .as_array()?;

    // Class A: writes/lists; Class B: reads. Unknown actions ignored.
    const CLASS_A: &[&str] = &[
        "PutObject",
        "CopyObject",
        "CompleteMultipartUpload",
        "CreateMultipartUpload",
        "UploadPart",
        "UploadPartCopy",
        "ListBucket",
        "ListBucketMultipartUploads",
        "ListParts",
        "ListBuckets",
        "PutBucket",
        "PutBucketCors",
        "DeleteBucket",
    ];
    const CLASS_B: &[&str] = &[
        "GetObject",
        "HeadObject",
        "HeadBucket",
        "GetBucketLocation",
        "GetBucketCors",
    ];

    let mut class_a = 0u64;
    let mut class_b = 0u64;
    for g in groups {
        let action = g
            .pointer("/dimensions/actionType")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let n = g
            .pointer("/sum/requests")
            .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|x| x.max(0.0) as u64)))
            .unwrap_or(0);
        if CLASS_A.iter().any(|a| a.eq_ignore_ascii_case(action)) {
            class_a = class_a.saturating_add(n);
        } else if CLASS_B.iter().any(|a| a.eq_ignore_ascii_case(action)) {
            class_b = class_b.saturating_add(n);
        }
    }
    Some((class_a, class_b))
}

pub async fn handle_get(env: &Env) -> Result<Response> {
    let month = utc_month_key();
    let day = utc_day_key();

    let azure_chars = read_meter(env, METER_AZURE_TRANSLATOR_CHARS, &month).await;

    // Fan out Cloudflare analytics reads.
    let (ai_neurons, worker_reqs, r2_bytes, r2_ops) = futures_join4(
        workers_ai_neurons_today(env),
        workers_requests_today(env),
        r2_storage_bytes(env),
        r2_ops_month(env),
    )
    .await;
    let d1_rows = d1_rows_today(env).await;

    let (r2_a, r2_b) = match r2_ops {
        Some(pair) => (Some(pair.0), Some(pair.1)),
        None => (None, None),
    };
    let (d1_read, d1_write) = match d1_rows {
        Some(pair) => (Some(pair.0), Some(pair.1)),
        None => (None, None),
    };

    let meters = vec![
        UsageMeter {
            id: "azure_translator".into(),
            provider: "Azure".into(),
            label: "Translator F0".into(),
            used: azure_chars.or(Some(0)),
            limit: AZURE_TRANSLATOR_CHARS_MONTH,
            unit: "chars".into(),
            period: "month".into(),
            period_key: month.clone(),
            source: "app".into(),
            note: Some(
                "Counted on cache-miss calls from this Worker (not full Azure portal usage)."
                    .into(),
            ),
        },
        UsageMeter {
            id: "workers_ai".into(),
            provider: "Cloudflare".into(),
            label: "Workers AI".into(),
            used: ai_neurons,
            limit: WORKERS_AI_NEURONS_DAY,
            unit: "neurons".into(),
            period: "day".into(),
            period_key: day.clone(),
            source: "cloudflare_graphql".into(),
            note: Some("Resets 00:00 UTC. Analytics may lag a few minutes.".into()),
        },
        UsageMeter {
            id: "workers_requests".into(),
            provider: "Cloudflare".into(),
            label: "Worker requests".into(),
            used: worker_reqs,
            limit: WORKERS_REQUESTS_DAY,
            unit: "requests".into(),
            period: "day".into(),
            period_key: day.clone(),
            source: "cloudflare_graphql".into(),
            note: Some("api-zhongli script · free plan daily cap.".into()),
        },
        UsageMeter {
            id: "d1_rows_read".into(),
            provider: "Cloudflare".into(),
            label: "D1 rows read".into(),
            used: d1_read,
            limit: D1_ROWS_READ_DAY,
            unit: "rows".into(),
            period: "day".into(),
            period_key: day.clone(),
            source: "cloudflare_graphql".into(),
            note: Some("zhongli-languages · free plan daily cap · resets 00:00 UTC.".into()),
        },
        UsageMeter {
            id: "d1_rows_written".into(),
            provider: "Cloudflare".into(),
            label: "D1 rows written".into(),
            used: d1_write,
            limit: D1_ROWS_WRITTEN_DAY,
            unit: "rows".into(),
            period: "day".into(),
            period_key: day.clone(),
            source: "cloudflare_graphql".into(),
            note: Some("zhongli-languages · free plan daily cap · resets 00:00 UTC.".into()),
        },
        UsageMeter {
            id: "r2_storage".into(),
            provider: "Cloudflare".into(),
            label: "R2 storage".into(),
            used: r2_bytes,
            limit: R2_STORAGE_BYTES,
            unit: "bytes".into(),
            period: "snapshot".into(),
            period_key: day.clone(),
            source: "cloudflare_graphql".into(),
            note: Some("storage-zhongli payload size.".into()),
        },
        UsageMeter {
            id: "r2_class_a".into(),
            provider: "Cloudflare".into(),
            label: "R2 Class A".into(),
            used: r2_a,
            limit: R2_CLASS_A_MONTH,
            unit: "ops".into(),
            period: "month".into(),
            period_key: month.clone(),
            source: "cloudflare_graphql".into(),
            note: Some("Writes / lists this month.".into()),
        },
        UsageMeter {
            id: "r2_class_b".into(),
            provider: "Cloudflare".into(),
            label: "R2 Class B".into(),
            used: r2_b,
            limit: R2_CLASS_B_MONTH,
            unit: "ops".into(),
            period: "month".into(),
            period_key: month,
            source: "cloudflare_graphql".into(),
            note: Some("Reads this month.".into()),
        },
    ];

    crate::json_response(
        200,
        &UsageResponse {
            as_of: now_iso(),
            meters,
        },
    )
}

/// Tiny 4-way join without pulling in futures crate extras (worker already has async).
async fn futures_join4<A, B, C, D>(
    a: A,
    b: B,
    c: C,
    d: D,
) -> (A::Output, B::Output, C::Output, D::Output)
where
    A: std::future::Future,
    B: std::future::Future,
    C: std::future::Future,
    D: std::future::Future,
{
    // Sequential is fine for admin-only infrequent panel; GraphQL is the heavy part.
    // Still start conceptually together via await order — wasm futures are cooperative.
    let a = a.await;
    let b = b.await;
    let c = c.await;
    let d = d.await;
    (a, b, c, d)
}
