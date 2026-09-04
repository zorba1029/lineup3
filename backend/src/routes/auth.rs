//! POST /signup, /login, /refresh, /logout, GET /me — PLAN.md §5.1 구현.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
    Json, Router,
};
use axum_extra::extract::cookie::CookieJar;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::auth::{
    extractor::AuthUser,
    jwt::{self, Claims, TokenKind},
    password,
};
use crate::error::AppError;
use crate::models::user::{UserPublic, UserRow};
use crate::util::line::extract_line_no;
use crate::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/signup", post(signup))
        .route("/login", post(login))
        .route("/refresh", post(refresh))
        .route("/logout", post(logout))
        .route("/logout-all", post(logout_all))
        .route("/sessions", get(list_sessions))
        .route("/sessions/:sid", delete(delete_session))
        .route("/me", get(me))
}

// ─────────────────────────── DTO ───────────────────────────

#[derive(Debug, Deserialize, Validate)]
pub struct SignupBody {
    #[validate(length(min = 3, max = 40))]
    pub username: String,
    #[validate(length(min = 6, max = 100))]
    pub password: String,
    #[validate(length(min = 1, max = 40))]
    pub name: String,
    #[validate(length(min = 2, max = 10))]
    pub dong: String,
    #[validate(length(min = 2, max = 10))]
    pub unit: String,
    #[validate(length(min = 9, max = 20))]
    pub phone: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct LoginBody {
    #[validate(length(min = 1, max = 40))]
    pub username: String,
    #[validate(length(min = 1, max = 100))]
    pub password: String,
}


#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub user: UserPublic,
    #[serde(rename = "accessToken")]
    pub access_token: String,
}

#[derive(Debug, Serialize)]
pub struct AccessOnlyResponse {
    #[serde(rename = "accessToken")]
    pub access_token: String,
}

#[derive(Debug, Serialize)]
pub struct MeResponse {
    pub user: UserPublic,
}

// ─────────────────────────── Handlers ───────────────────────────

async fn signup(
    State(state): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(body): Json<SignupBody>,
) -> Result<(CookieJar, Json<AuthResponse>), AppError> {
    body.validate()
        .map_err(|e| AppError::BadRequest(e.to_string()))?;

    let line_no = extract_line_no(&body.unit)?;
    let pw_hash = password::hash(&body.password)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("hash failed: {e}")))?;

    let res = sqlx::query(
        "INSERT INTO users (username, password_hash, name, dong, unit, line_no, phone) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&body.username)
    .bind(&pw_hash)
    .bind(&body.name)
    .bind(&body.dong)
    .bind(&body.unit)
    .bind(&line_no)
    .bind(&body.phone)
    .execute(&state.db)
    .await
    .map_err(map_unique_violation)?;

    let id = res.last_insert_id();
    let row = fetch_by_id(&state, id).await?;
    start_session(&state, jar, &headers, row).await
}

async fn login(
    State(state): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<(CookieJar, Json<AuthResponse>), AppError> {
    body.validate()
        .map_err(|e| AppError::BadRequest(e.to_string()))?;

    let row: Option<UserRow> = sqlx::query_as(
        "SELECT id, username, password_hash, name, dong, unit, line_no, phone \
         FROM users WHERE username = ?",
    )
    .bind(&body.username)
    .fetch_optional(&state.db)
    .await?;

    let row = row.ok_or(AppError::Unauthorized)?;
    if !password::verify(&body.password, &row.password_hash).unwrap_or(false) {
        return Err(AppError::Unauthorized);
    }

    start_session(&state, jar, &headers, row).await
}

async fn refresh(
    State(state): State<AppState>,
    jar: CookieJar,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    match refresh_inner(&state, &jar).await {
        Ok((jar, json)) => (jar, json).into_response(),
        Err(e @ (AppError::Unauthorized | AppError::ReuseDetected)) => {
            let jar = jar.add(crate::auth::cookie::clear_refresh_cookie(
                state.cookie_secure, state.cookie_domain.as_deref()));
            (jar, e).into_response()
        }
        Err(e) => e.into_response(),
    }
}

async fn refresh_inner(
    state: &AppState,
    jar: &CookieJar,
) -> Result<(CookieJar, Json<AccessOnlyResponse>), AppError> {
    let Some(cookie) = jar.get(crate::auth::cookie::REFRESH_COOKIE) else {
        return Err(AppError::Unauthorized);
    };
    let claims = jwt::decode(state.jwt_secret.as_ref(), cookie.value())
        .map_err(|_| AppError::Unauthorized)?;
    if claims.kind != TokenKind::Refresh {
        return Err(AppError::Unauthorized);
    }

    let row = fetch_by_id(state, claims.user_id).await.map_err(|e| match e {
        // 유효 서명 + 삭제된 유저: 404가 아니라 401 + removal 쿠키 (스펙 §3.4)
        AppError::NotFound => AppError::Unauthorized,
        other => other,
    })?;
    let pair = issue_token_pair(state, &row, &claims.sid)?;
    let sessions = state.sessions();

    use crate::auth::session::RotateOutcome;
    match sessions
        .rotate(&claims.sid, &claims.jti, &pair.refresh_jti, &pair.access_jti,
                state.jwt_refresh_ttl_sec)
        .await?
    {
        RotateOutcome::Ok => {
            let jar = jar.clone().add(crate::auth::cookie::build_refresh_cookie(
                pair.refresh, state.jwt_refresh_ttl_sec,
                state.cookie_secure, state.cookie_domain.as_deref(),
            ));
            Ok((jar, Json(AccessOnlyResponse { access_token: pair.access })))
        }
        RotateOutcome::Reused => {
            if let Some(revoked) = sessions.revoke(&claims.sid).await? {
                sessions
                    .deny_access(&revoked.cur_access_jti, state.jwt_access_ttl_sec)
                    .await?;
            }
            tracing::warn!(user_id = claims.user_id, sid = %claims.sid, "refresh token reuse detected");
            Err(AppError::ReuseDetected)
        }
        RotateOutcome::Gone => Err(AppError::Unauthorized),
    }
}

/// 로그아웃 — access가 만료됐어도 동작해야 하므로 인증을 강제하지 않고 쿠키로 세션 식별.
async fn logout(
    State(state): State<AppState>,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), AppError> {
    if let Some(cookie) = jar.get(crate::auth::cookie::REFRESH_COOKIE) {
        // 서명이 깨졌거나 만료여도 조용히 무시 — 로그아웃은 멱등
        if let Ok(claims) = jwt::decode(state.jwt_secret.as_ref(), cookie.value()) {
            if claims.kind == TokenKind::Refresh {
                let sessions = state.sessions();
                if let Some(revoked) = sessions.revoke(&claims.sid).await? {
                    sessions
                        .deny_access(&revoked.cur_access_jti, state.jwt_access_ttl_sec)
                        .await?;
                }
            }
        }
    }
    let jar = jar.add(crate::auth::cookie::clear_refresh_cookie(
        state.cookie_secure, state.cookie_domain.as_deref()));
    Ok((jar, StatusCode::NO_CONTENT))
}

async fn me(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<MeResponse>, AppError> {
    let row = fetch_by_id(&state, auth.user_id).await?;
    Ok(Json(MeResponse {
        user: UserPublic::from(row),
    }))
}

// ─────────────────────────── 세션 API ───────────────────────────

#[derive(Debug, Serialize)]
struct SessionItem {
    sid: String,
    device: String,
    #[serde(rename = "createdAt")]
    created_at: i64,
    #[serde(rename = "lastUsedAt")]
    last_used_at: i64,
    current: bool,
}

async fn list_sessions(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<serde_json::Value>, AppError> {
    let sessions = state.sessions().list(auth.user_id).await?;
    let items: Vec<SessionItem> = sessions
        .into_iter()
        .map(|s| SessionItem {
            current: s.sid == auth.sid,
            sid: s.sid,
            device: s.device,
            created_at: s.created_at,
            last_used_at: s.last_used_at,
        })
        .collect();
    Ok(Json(serde_json::json!({ "sessions": items })))
}

async fn delete_session(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(sid): Path<String>,
) -> Result<StatusCode, AppError> {
    let sessions = state.sessions();
    match sessions.owner_of(&sid).await? {
        Some(uid) if uid == auth.user_id => {
            if let Some(revoked) = sessions.revoke(&sid).await? {
                sessions
                    .deny_access(&revoked.cur_access_jti, state.jwt_access_ttl_sec)
                    .await?;
            }
            Ok(StatusCode::NO_CONTENT)
        }
        // 타인 세션은 존재 여부를 숨긴다 — 404
        _ => Err(AppError::NotFound),
    }
}

async fn logout_all(
    State(state): State<AppState>,
    auth: AuthUser,
    jar: CookieJar,
) -> Result<(CookieJar, StatusCode), AppError> {
    state
        .sessions()
        .revoke_all(auth.user_id, state.jwt_access_ttl_sec)
        .await?;
    let jar = jar.add(crate::auth::cookie::clear_refresh_cookie(
        state.cookie_secure,
        state.cookie_domain.as_deref(),
    ));
    Ok((jar, StatusCode::NO_CONTENT))
}

// ─────────────────────────── helpers ───────────────────────────

fn user_agent(headers: &HeaderMap) -> String {
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("unknown")
        .chars().take(200).collect()
}

/// 세션 생성 + 토큰 발급 + 쿠키 장착. signup/login 공용.
async fn start_session(
    state: &AppState, jar: CookieJar, headers: &HeaderMap, row: UserRow,
) -> Result<(CookieJar, Json<AuthResponse>), AppError> {
    let sid = uuid::Uuid::now_v7().to_string();
    let pair = issue_token_pair(state, &row, &sid)?;
    state
        .sessions()
        .create(row.id, &sid, &pair.refresh_jti, &pair.access_jti,
                &user_agent(headers), state.jwt_refresh_ttl_sec)
        .await?;
    let jar = jar.add(crate::auth::cookie::build_refresh_cookie(
        pair.refresh, state.jwt_refresh_ttl_sec,
        state.cookie_secure, state.cookie_domain.as_deref(),
    ));
    Ok((jar, Json(AuthResponse { user: UserPublic::from(row), access_token: pair.access })))
}

async fn fetch_by_id(state: &AppState, id: u64) -> Result<UserRow, AppError> {
    sqlx::query_as::<_, UserRow>(
        "SELECT id, username, password_hash, name, dong, unit, line_no, phone \
         FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound)
}

pub(crate) struct TokenPair {
    pub access: String,
    pub access_jti: String,
    pub refresh: String,
    pub refresh_jti: String,
}

fn encode_token(
    state: &AppState,
    row: &UserRow,
    kind: TokenKind,
    sid: &str,
) -> Result<(String, String), AppError> {
    let ttl = match kind {
        TokenKind::Access => state.jwt_access_ttl_sec,
        TokenKind::Refresh => state.jwt_refresh_ttl_sec,
    };
    let jti = uuid::Uuid::now_v7().to_string();
    let now = chrono::Utc::now().timestamp();
    let claims = Claims {
        user_id: row.id,
        dong: row.dong.clone(),
        line_no: row.line_no.clone(),
        kind,
        jti: jti.clone(),
        sid: sid.to_string(),
        iat: now,
        exp: now + ttl,
    };
    let token = jwt::encode(state.jwt_secret.as_ref(), &claims)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("jwt encode failed: {e}")))?;
    Ok((token, jti))
}

fn issue_token_pair(state: &AppState, row: &UserRow, sid: &str) -> Result<TokenPair, AppError> {
    let (access, access_jti) = encode_token(state, row, TokenKind::Access, sid)?;
    let (refresh, refresh_jti) = encode_token(state, row, TokenKind::Refresh, sid)?;
    Ok(TokenPair { access, access_jti, refresh, refresh_jti })
}

/// MySQL UNIQUE constraint 위반(코드 1062 / SQLSTATE 23000)을 409 Conflict로 변환.
fn map_unique_violation(e: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(ref dbe) = e {
        if dbe.code().as_deref() == Some("23000") {
            return AppError::Conflict("이미 사용 중인 아이디입니다".into());
        }
    }
    AppError::Db(e)
}
