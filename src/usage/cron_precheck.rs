/// Word-fix cron free-tier guard: pause for the rest of the UTC day when any
/// of workers_requests / d1_rows_read / d1_rows_written is ≥ 70%.
///
/// Pause flag lives in `LANGUAGES_CACHE` with a TTL until next UTC midnight.
/// GraphQL lookup failures fail-open for this tick (log + allow run) but still
/// honor an existing KV pause from an earlier successful ≥70% check.

const LANGUAGES_CACHE_KV: &str = "LANGUAGES_CACHE";
const WORD_FIX_USAGE_PAUSE_PREFIX: &str = "word_fix:usage_pause:";
const CRON_USAGE_PAUSE_THRESHOLD_PCT: u64 = 70;

/// Returns `true` when the word-fix cron should run this tick.
pub async fn word_fix_cron_allowed(env: &Env) -> bool {
    let day = utc_day_key();
    let pause_key = format!("{WORD_FIX_USAGE_PAUSE_PREFIX}{day}");

    if kv_pause_set(env, &pause_key).await {
        console_log!("word_fix_cron: paused for UTC day {day} (KV flag)");
        return false;
    }

    match evaluate_cron_usage_meters(env).await {
        CronUsageDecision::Allow => true,
        CronUsageDecision::Pause { reason } => {
            console_log!("word_fix_cron: pausing for UTC day {day}: {reason}");
            set_kv_pause(env, &pause_key).await;
            false
        }
        CronUsageDecision::LookupFailed => {
            console_error!(
                "word_fix_cron: usage GraphQL lookup failed; fail-open this tick"
            );
            true
        }
    }
}

enum CronUsageDecision {
    Allow,
    Pause { reason: String },
    LookupFailed,
}

async fn evaluate_cron_usage_meters(env: &Env) -> CronUsageDecision {
    let (worker_reqs, d1_rows) = futures_join2(workers_requests_today(env), d1_rows_today(env)).await;

    let mut any_ok = false;
    let mut over: Option<String> = None;

    if let Some(used) = worker_reqs {
        any_ok = true;
        if meter_at_or_above_threshold(used, WORKERS_REQUESTS_DAY) {
            over = Some(format!(
                "workers_requests {used}/{WORKERS_REQUESTS_DAY} ≥ {CRON_USAGE_PAUSE_THRESHOLD_PCT}%"
            ));
        }
    }

    match d1_rows {
        Some((reads, writes)) => {
            any_ok = true;
            if over.is_none() && meter_at_or_above_threshold(reads, D1_ROWS_READ_DAY) {
                over = Some(format!(
                    "d1_rows_read {reads}/{D1_ROWS_READ_DAY} ≥ {CRON_USAGE_PAUSE_THRESHOLD_PCT}%"
                ));
            }
            if over.is_none() && meter_at_or_above_threshold(writes, D1_ROWS_WRITTEN_DAY) {
                over = Some(format!(
                    "d1_rows_written {writes}/{D1_ROWS_WRITTEN_DAY} ≥ {CRON_USAGE_PAUSE_THRESHOLD_PCT}%"
                ));
            }
        }
        None => {}
    }

    if let Some(reason) = over {
        return CronUsageDecision::Pause { reason };
    }
    if !any_ok {
        return CronUsageDecision::LookupFailed;
    }
    CronUsageDecision::Allow
}

fn meter_at_or_above_threshold(used: u64, limit: u64) -> bool {
    if limit == 0 {
        return false;
    }
    used.saturating_mul(100) >= limit.saturating_mul(CRON_USAGE_PAUSE_THRESHOLD_PCT)
}

fn secs_until_next_utc_midnight() -> u64 {
    let now = Timestamp::now().as_second();
    let next = (now.div_euclid(86_400) + 1) * 86_400;
    (next - now).max(60) as u64
}

async fn kv_pause_set(env: &Env, key: &str) -> bool {
    let Ok(kv) = env.kv(LANGUAGES_CACHE_KV) else {
        return false;
    };
    match kv.get(key).text().await {
        Ok(Some(val)) if !val.is_empty() => true,
        Ok(_) => false,
        Err(err) => {
            console_error!("word_fix_cron: pause kv get: {err}");
            false
        }
    }
}

async fn set_kv_pause(env: &Env, key: &str) {
    let Ok(kv) = env.kv(LANGUAGES_CACHE_KV) else {
        console_error!("word_fix_cron: LANGUAGES_CACHE binding missing; cannot persist pause");
        return;
    };
    let ttl = secs_until_next_utc_midnight();
    match kv.put(key, "1") {
        Ok(putter) => {
            if let Err(err) = putter.expiration_ttl(ttl).execute().await {
                console_error!("word_fix_cron: pause kv put: {err}");
            }
        }
        Err(err) => console_error!("word_fix_cron: pause kv put build: {err}"),
    }
}

async fn futures_join2<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let a = a.await;
    let b = b.await;
    (a, b)
}

#[cfg(test)]
mod cron_precheck_tests {
    use super::meter_at_or_above_threshold;

    #[test]
    fn threshold_exact_70_percent() {
        assert!(meter_at_or_above_threshold(70, 100));
        assert!(!meter_at_or_above_threshold(69, 100));
    }

    #[test]
    fn threshold_workers_free_cap() {
        // 70% of 100_000 = 70_000
        assert!(meter_at_or_above_threshold(70_000, 100_000));
        assert!(!meter_at_or_above_threshold(69_999, 100_000));
    }

    #[test]
    fn threshold_d1_write_free_cap() {
        // 70% of 100_000 = 70_000
        assert!(meter_at_or_above_threshold(70_000, 100_000));
        assert!(!meter_at_or_above_threshold(69_999, 100_000));
    }

    #[test]
    fn threshold_d1_read_free_cap() {
        // 70% of 5_000_000 = 3_500_000
        assert!(meter_at_or_above_threshold(3_500_000, 5_000_000));
        assert!(!meter_at_or_above_threshold(3_499_999, 5_000_000));
    }

    #[test]
    fn zero_limit_never_triggers() {
        assert!(!meter_at_or_above_threshold(1, 0));
    }
}
