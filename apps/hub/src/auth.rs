use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
};
use sqlx::SqlitePool;

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: i64,
    pub _username: String,
}

pub async fn require_auth(
    State(pool): State<SqlitePool>,
    mut req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    let user =
        sqlx::query_as::<_, (i64, String)>("SELECT id, username FROM users WHERE api_token = ?")
            .bind(token)
            .fetch_optional(&pool)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .ok_or(StatusCode::UNAUTHORIZED)?;

    req.extensions_mut().insert(AuthUser {
        id: user.0,
        _username: user.1,
    });

    Ok(next.run(req).await)
}
