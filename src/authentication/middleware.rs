use super::verifier::{JwtVerifier, UserId};
use actix_web::http::Method;
use actix_web::{
    body::MessageBody,
    dev::{ServiceRequest, ServiceResponse},
    error::InternalError,
    http::header::{HeaderMap, AUTHORIZATION},
    middleware::Next,
    web, HttpMessage, HttpResponse,
};
use anyhow::anyhow;
use serde::Serialize;

#[derive(Serialize)]
struct ErrorResponse {
    message: String,
}

fn extract_token_from_header(headers: &HeaderMap) -> Result<&str, anyhow::Error> {
    let header = headers
        .get(AUTHORIZATION)
        .ok_or_else(|| anyhow!("Authorization header is missing"))?;

    let auth_header = header
        .to_str()
        .map_err(|_| anyhow!("Authorization header contains invalid characters"))?;

    auth_header
        .strip_prefix("Bearer ")
        .ok_or_else(|| anyhow!("Authorization scheme is not Bearer"))
}

pub async fn try_extract_user_id(headers: &HeaderMap, verifier: &JwtVerifier) -> Option<UserId> {
    let token = extract_token_from_header(headers).ok()?;
    verifier.verify(token).await.ok()
}

fn create_unauthorized_response() -> HttpResponse {
    let error_response = ErrorResponse {
        message: "Unauthorized access".to_string(),
    };

    HttpResponse::Unauthorized()
        .content_type("application/json")
        .insert_header(("Access-Control-Allow-Origin", "*"))
        .insert_header((
            "Access-Control-Allow-Methods",
            "GET, POST, PUT, DELETE, OPTIONS",
        ))
        .insert_header((
            "Access-Control-Allow-Headers",
            "Authorization, Content-Type",
        ))
        .json(error_response)
}

fn unauthorized(reason: anyhow::Error) -> actix_web::Error {
    // The specific reason is logged internally; the client only gets a generic 401.
    InternalError::from_response(reason, create_unauthorized_response()).into()
}

pub async fn reject_unauthorized_users(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, actix_web::Error> {
    if req.method() == Method::OPTIONS {
        return next.call(req).await;
    }

    let verifier = req.app_data::<web::Data<JwtVerifier>>().ok_or_else(|| {
        InternalError::from_response(
            anyhow!("JWT verifier not found in app data"),
            HttpResponse::InternalServerError()
                .content_type("application/json")
                .json(ErrorResponse {
                    message: "Internal server error".to_string(),
                }),
        )
    })?;

    let token = extract_token_from_header(req.headers())
        .map_err(|e| unauthorized(anyhow!("Authentication failed: {e}")))?;

    let user_id = verifier
        .verify(token)
        .await
        .map_err(|e| unauthorized(e.into()))?;

    req.extensions_mut().insert(user_id);
    next.call(req).await
}
