#[derive(Debug, Deserialize)]
struct CountRow {
    c: i64,
}

fn opt_str(value: Option<&str>) -> JsValue {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => JsValue::from_str(s),
        None => JsValue::NULL,
    }
}

fn opt_i64(value: Option<i64>) -> JsValue {
    match value {
        Some(v) => JsValue::from_f64(v as f64),
        None => JsValue::NULL,
    }
}

fn normalize_category(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "travel" => "Travel".into(),
        "groceries" | "grocery" => "Groceries".into(),
        "rent" => "Rent".into(),
        "electricity" | "power" | "utilities" => "Electricity".into(),
        "restaurant" | "restaurants" | "dining" => "Restaurant".into(),
        "withdraw" | "withdrawal" | "atm" | "cash" => "Withdraw".into(),
        "income" | "salary" | "gehalt" | "lohn" | "payroll" => "Income".into(),
        "other" | "" => "Other".into(),
        _ => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "Other".into()
            } else {
                // Only allow the known enum — never persist free-form AI drift.
                "Other".into()
            }
        }
    }
}

fn is_allowed_category(raw: &str) -> bool {
    matches!(
        normalize_category(raw).as_str(),
        "Travel"
            | "Groceries"
            | "Rent"
            | "Electricity"
            | "Restaurant"
            | "Withdraw"
            | "Income"
            | "Other"
    )
}

/// Collapse contract IDs / Abo numbers so "DB Vertrieb GmbH Abo 465…" and
/// "DB Vertrieb GmbH Abo 670…" share one subscription group.
fn subscription_group_key(payee: &str) -> String {
    scrub_subscription_payee(payee)
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, 'ä' | 'ö' | 'ü' | 'ß') {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn subscription_display_name(payee: &str) -> String {
    let cleaned = scrub_subscription_payee(payee)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        payee.trim().to_string()
    } else {
        cleaned
    }
}

fn scrub_subscription_payee(payee: &str) -> String {
    // SEPA often appends "//Berlin/…" location tails — drop them so Urban Sports merges.
    let head = payee.split("//").next().unwrap_or(payee);
    let chars: Vec<char> = head.chars().collect();
    let mut out = String::with_capacity(head.len());
    let mut i = 0;
    while i < chars.len() {
        // "Abo" + optional space + digits
        if matches_ignore_case(&chars[i..], &['a', 'b', 'o']) {
            let mut j = i + 3;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let digits_start = j;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits_start {
                out.push(' ');
                i = j;
                continue;
            }
        }
        // "zum" + DD.MM.YYYY
        if matches_ignore_case(&chars[i..], &['z', 'u', 'm']) {
            let mut j = i + 3;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if is_dotted_date(&chars[j..]) {
                out.push(' ');
                i = j + 10;
                continue;
            }
        }
        // ISO datetime YYYY-MM-DDTHH:MM(:SS)? or bare ISO date
        if let Some(len) = iso_datetime_len(&chars[i..]) {
            out.push(' ');
            i += len;
            continue;
        }
        // runs of 6+ digits (contract / mandate ids)
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i - start >= 6 {
                out.push(' ');
            } else {
                for ch in &chars[start..i] {
                    out.push(*ch);
                }
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Length of an ISO date (`YYYY-MM-DD`) or datetime (`YYYY-MM-DDTHH:MM[:SS]`) at `chars`, if any.
fn iso_datetime_len(chars: &[char]) -> Option<usize> {
    if chars.len() < 10
        || !chars[0].is_ascii_digit()
        || !chars[1].is_ascii_digit()
        || !chars[2].is_ascii_digit()
        || !chars[3].is_ascii_digit()
        || chars[4] != '-'
        || !chars[5].is_ascii_digit()
        || !chars[6].is_ascii_digit()
        || chars[7] != '-'
        || !chars[8].is_ascii_digit()
        || !chars[9].is_ascii_digit()
    {
        return None;
    }
    let mut len = 10;
    if chars.len() >= 16
        && chars[10].eq_ignore_ascii_case(&'t')
        && chars[11].is_ascii_digit()
        && chars[12].is_ascii_digit()
        && chars[13] == ':'
        && chars[14].is_ascii_digit()
        && chars[15].is_ascii_digit()
    {
        len = 16;
        if chars.len() >= 19
            && chars[16] == ':'
            && chars[17].is_ascii_digit()
            && chars[18].is_ascii_digit()
        {
            len = 19;
        }
    }
    Some(len)
}

fn matches_ignore_case(haystack: &[char], needle: &[char]) -> bool {
    if haystack.len() < needle.len() {
        return false;
    }
    haystack
        .iter()
        .zip(needle.iter())
        .all(|(h, n)| h.eq_ignore_ascii_case(n))
}

fn is_dotted_date(chars: &[char]) -> bool {
    chars.len() >= 10
        && chars[0].is_ascii_digit()
        && chars[1].is_ascii_digit()
        && chars[2] == '.'
        && chars[3].is_ascii_digit()
        && chars[4].is_ascii_digit()
        && chars[5] == '.'
        && chars[6].is_ascii_digit()
        && chars[7].is_ascii_digit()
        && chars[8].is_ascii_digit()
        && chars[9].is_ascii_digit()
}
