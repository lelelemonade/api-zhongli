pub async fn handle(req: Request, env: Env, path: &str, method: Method) -> Result<Response> {
    let path = path.trim_end_matches('/');

    if let Err((code, err)) = require_admin(&env, &req) {
        return json_err(code, err);
    }

    if path == "/finance/write" && method == Method::Post {
        let prefix = finance_prefix(&env);
        return match credentials::issue_r2_temp_credentials_for_prefix(
            &env,
            "object-read-write",
            &prefix,
        )
        .await
        {
            Ok(creds) => crate::json_response(200, &creds),
            Err(err) => {
                console_error!("failed to mint finance R2 write credentials: {err}");
                json_err(500, err)
            }
        };
    }

    if path == "/finance/import" && method == Method::Post {
        return import_statement(req, &env).await;
    }

    if path == "/finance/overview" && method == Method::Get {
        return overview(&env).await;
    }

    if path == "/finance/statements" && method == Method::Get {
        return list_statements(&env).await;
    }

    if path == "/finance/transactions" && method == Method::Get {
        return list_transactions(&req, &env).await;
    }

    if path == "/finance/transactions/bulk-patch" && method == Method::Post {
        return bulk_patch_transactions(req, &env).await;
    }

    if path == "/finance/transactions/classify" && method == Method::Post {
        return classify_other_transactions(req, &env).await;
    }

    if let Some(rest) = path.strip_prefix("/finance/transactions/") {
        if !rest.is_empty() && !rest.contains('/') && method == Method::Patch {
            return patch_transaction(req, &env, rest).await;
        }
    }

    json_err(404, format!("not found: {method:?} {path}"))
}
