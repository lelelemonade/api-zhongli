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
