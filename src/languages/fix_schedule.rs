/// Only invent new translation stubs when the source lemma is common enough.
/// `frequency_rank` NULL (unknown) → do not create new linked rows.
const LINK_CREATE_MAX_FREQUENCY_RANK: i64 = 10_000;

const WORD_FIX_CURSOR_KEY: &str = "word_fix_cursor";

fn source_allows_new_link_words(frequency_rank: Option<i64>) -> bool {
    matches!(frequency_rank, Some(rank) if (1..=LINK_CREATE_MAX_FREQUENCY_RANK).contains(&rank))
}

async fn read_app_state(database: &D1Database, key: &str) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct StateRow {
        value: String,
    }
    let row = database
        .prepare("SELECT value FROM app_state WHERE key = ?")
        .bind(&[JsValue::from_str(key)])?
        .first::<StateRow>(None)
        .await?;
    Ok(row.map(|r| r.value))
}

async fn write_app_state(database: &D1Database, key: &str, value: &str) -> Result<()> {
    let now = now_secs();
    database
        .prepare(
            "INSERT INTO app_state (key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET
               value = excluded.value,
               updated_at = excluded.updated_at",
        )
        .bind(&[
            JsValue::from_str(key),
            JsValue::from_str(value),
            JsValue::from_f64(now as f64),
        ])?
        .run()
        .await?;
    Ok(())
}

/// Next word after `cursor` by id order (wraps to the first id). One row read.
async fn next_word_after_cursor(
    database: &D1Database,
    cursor: &str,
) -> Result<Option<WordRow>> {
    let after = if cursor.is_empty() {
        None
    } else {
        database
            .prepare(&format!(
                "{WORD_SELECT} WHERE id > ? ORDER BY id ASC LIMIT 1"
            ))
            .bind(&[JsValue::from_str(cursor)])?
            .first::<WordRow>(None)
            .await?
    };
    if after.is_some() {
        return Ok(after);
    }
    // Wrap (or cold start with empty cursor).
    database
        .prepare(&format!("{WORD_SELECT} ORDER BY id ASC LIMIT 1"))
        .first::<WordRow>(None)
        .await
}

/// Cloudflare cron: up to 10 cursor steps per minute (`* * * * *`).
/// Advances `app_state.word_fix_cursor` by id; skips rows at enrich target version; fixes one stale row per step.
/// Skips the whole tick when free-tier UTC-day usage is ≥70% (Workers requests / D1 read / D1 write).
pub async fn run_scheduled_word_fix(env: &Env) -> Result<()> {
    if !crate::usage::word_fix_cron_allowed(env).await {
        return Ok(());
    }
    const BATCH: usize = 10;
    let database = db(env)?;
    for i in 0..BATCH {
        match advance_word_fix_cursor(env, &database).await {
            Ok(summary) => {
                console_log!("word_fix_cron [{}/{}]: {}", i + 1, BATCH, summary);
                if summary.starts_with("idle:") {
                    break;
                }
            }
            Err(err) => {
                console_error!("word_fix_cron failed: {err}");
                return Err(err);
            }
        }
    }
    Ok(())
}

async fn advance_word_fix_cursor(env: &Env, database: &D1Database) -> Result<String> {
    let cursor = read_app_state(database, WORD_FIX_CURSOR_KEY)
        .await?
        .unwrap_or_default();
    let Some(row) = next_word_after_cursor(database, &cursor).await? else {
        return Ok("idle: no words".into());
    };
    // Always advance past this id so the next step is O(1) by primary key.
    write_app_state(database, WORD_FIX_CURSOR_KEY, &row.id).await?;

    if row.version >= WORD_ENRICH_TARGET_VERSION {
        return Ok(format!(
            "skip current id={} lemma={} version={}",
            row.id, row.lemma, row.version
        ));
    }

    match fix_word_by_id(env, &row.id).await? {
        Some((_final_id, summary)) => Ok(summary),
        None => Ok(format!("skipped missing id={}", row.id)),
    }
}
