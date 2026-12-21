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
