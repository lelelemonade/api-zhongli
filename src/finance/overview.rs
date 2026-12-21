async fn overview(env: &Env) -> Result<Response> {
    let database = db(env)?;

    let monthly_spend = database
        .prepare(
            "SELECT substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                    SUM(CASE WHEN amount_cents < 0 THEN -amount_cents ELSE 0 END) AS spend_cents,
                    SUM(CASE WHEN amount_cents > 0 THEN amount_cents ELSE 0 END) AS income_cents
             FROM finance_transactions
             WHERE COALESCE(booking_date, value_date, '') != ''
             GROUP BY month
             ORDER BY month ASC",
        )
        .all()
        .await?
        .results::<MonthSpendRow>()?;

    let category_totals = database
        .prepare(
            "SELECT category,
                    SUM(CASE WHEN amount_cents < 0 THEN -amount_cents ELSE 0 END) AS spend_cents
             FROM finance_transactions
             WHERE category != 'Income'
             GROUP BY category
             ORDER BY spend_cents DESC",
        )
        .all()
        .await?
        .results::<CategorySpendRow>()?;

    let category_by_month = database
        .prepare(
            "SELECT substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                    category,
                    SUM(CASE WHEN amount_cents < 0 THEN -amount_cents ELSE 0 END) AS spend_cents
             FROM finance_transactions
             WHERE COALESCE(booking_date, value_date, '') != ''
               AND category != 'Income'
             GROUP BY month, category
             ORDER BY month ASC, category ASC",
        )
        .all()
        .await?
        .results::<MonthCategorySpendRow>()?;

    // Prefer statement closing balances; fall back to last txn balance in month.
    let mut monthly_balances = database
        .prepare(
            "SELECT substr(COALESCE(period_end, period_start, ''), 1, 7) AS month,
                    closing_balance_cents AS balance_cents
             FROM finance_statements
             WHERE closing_balance_cents IS NOT NULL
               AND COALESCE(period_end, period_start, '') != ''
             ORDER BY month ASC",
        )
        .all()
        .await?
        .results::<BalanceRow>()?;

    if monthly_balances.is_empty() {
        monthly_balances = database
            .prepare(
                "SELECT month, balance_cents FROM (
                    SELECT substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                           balance_after_cents AS balance_cents,
                           ROW_NUMBER() OVER (
                             PARTITION BY substr(COALESCE(booking_date, value_date, ''), 1, 7)
                             ORDER BY COALESCE(booking_date, value_date, '') DESC, created_at DESC
                           ) AS rn
                    FROM finance_transactions
                    WHERE balance_after_cents IS NOT NULL
                      AND COALESCE(booking_date, value_date, '') != ''
                 ) WHERE rn = 1
                 ORDER BY month ASC",
            )
            .all()
            .await?
            .results::<BalanceRow>()
            .unwrap_or_default();
    }

    let subscription_rows = database
        .prepare(
            "SELECT COALESCE(NULLIF(TRIM(payee), ''), '(unknown)') AS payee,
                    amount_cents,
                    substr(COALESCE(booking_date, value_date, ''), 1, 7) AS month,
                    COALESCE(booking_date, value_date) AS booking_date
             FROM finance_transactions
             WHERE is_subscription = 1 AND amount_cents < 0
               AND COALESCE(booking_date, value_date, '') != ''",
        )
        .all()
        .await?
        .results::<SubscriptionTxnRow>()?;

    let subscriptions = aggregate_subscriptions(subscription_rows);

    let statement_count = database
        .prepare("SELECT COUNT(*) as c FROM finance_statements")
        .first::<CountRow>(None)
        .await?
        .map(|r| r.c)
        .unwrap_or(0);
    let transaction_count = database
        .prepare("SELECT COUNT(*) as c FROM finance_transactions")
        .first::<CountRow>(None)
        .await?
        .map(|r| r.c)
        .unwrap_or(0);

    crate::json_response(
        200,
        &json!({
            "statement_count": statement_count,
            "transaction_count": transaction_count,
            "monthly_spend": monthly_spend,
            "category_totals": category_totals,
            "category_by_month": category_by_month,
            "monthly_balances": monthly_balances,
            "subscriptions": subscriptions,
        }),
    )
}

fn aggregate_subscriptions(rows: Vec<SubscriptionTxnRow>) -> Vec<SubscriptionOut> {
    use std::collections::BTreeMap;

    struct Acc {
        display: String,
        amounts: Vec<i64>,
        last_booking_date: Option<String>,
        charge_count: i64,
        monthly: BTreeMap<String, i64>,
    }

    let mut groups: BTreeMap<String, Acc> = BTreeMap::new();
    for row in rows {
        let key = subscription_group_key(&row.payee);
        let key = if key.is_empty() {
            "(unknown)".to_string()
        } else {
            key
        };
        let display = subscription_display_name(&row.payee);
        let spend = -row.amount_cents;
        let entry = groups.entry(key).or_insert_with(|| Acc {
            display: display.clone(),
            amounts: Vec::new(),
            last_booking_date: None,
            charge_count: 0,
            monthly: BTreeMap::new(),
        });
        if display.len() < entry.display.len() || entry.display == "(unknown)" {
            entry.display = display;
        }
        entry.amounts.push(spend);
        entry.charge_count += 1;
        if !row.month.is_empty() {
            *entry.monthly.entry(row.month).or_insert(0) += spend;
        }
        match (&entry.last_booking_date, &row.booking_date) {
            (None, Some(d)) => entry.last_booking_date = Some(d.clone()),
            (Some(a), Some(b)) if b > a => entry.last_booking_date = Some(b.clone()),
            _ => {}
        }
    }

    let mut out: Vec<SubscriptionOut> = groups
        .into_iter()
        .map(|(group_key, acc)| {
            let typical = if acc.amounts.is_empty() {
                0
            } else {
                let sum: i64 = acc.amounts.iter().sum();
                (sum as f64 / acc.amounts.len() as f64).round() as i64
            };
            SubscriptionOut {
                payee: acc.display,
                group_key,
                typical_amount_cents: typical,
                last_booking_date: acc.last_booking_date,
                charge_count: acc.charge_count,
                monthly: acc
                    .monthly
                    .into_iter()
                    .map(|(month, spend_cents)| SubscriptionMonthSpend { month, spend_cents })
                    .collect(),
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.typical_amount_cents
            .cmp(&a.typical_amount_cents)
            .then_with(|| a.payee.cmp(&b.payee))
    });
    out
}
