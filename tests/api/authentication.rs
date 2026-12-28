use crate::helpers::{
    jwks_response, sign_token, spawn_app, TestApp, TEST_KID, TEST_SIGNING_KEY,
    UNTRUSTED_SIGNING_KEY,
};
use jsonwebtoken::{encode, EncodingKey, Header};
use std::time::Duration;
use wiremock::matchers::path;
use wiremock::{Mock, ResponseTemplate};

fn valid_claims(app: &TestApp) -> serde_json::Value {
    app.id_token_claims(&app.test_user.user_id.to_string())
}

async fn assert_rejected(app: &TestApp, token: String) {
    let response = app.get_user_me(Some(token)).await;
    assert_eq!(response.status().as_u16(), 401);
}

async fn jwks_fetch_count(app: &TestApp) -> usize {
    app.jwks_server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/.well-known/jwks.json")
        .count()
}

#[tokio::test]
async fn valid_id_token_is_accepted() {
    let app = spawn_app().await;

    let response = app.get_user_me(Some(app.get_test_user_token().await)).await;

    assert_eq!(response.status().as_u16(), 200);
}

#[tokio::test]
async fn non_bearer_scheme_is_rejected() {
    let app = spawn_app().await;
    let token = app.get_test_user_token().await;

    let response = app
        .api_client
        .get(format!("{}/v1/users/me", app.address))
        .header("Authorization", format!("Basic {token}"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status().as_u16(), 401);
}

#[tokio::test]
async fn malformed_token_is_rejected() {
    let app = spawn_app().await;
    assert_rejected(&app, "not-a-jwt".to_string()).await;
}

#[tokio::test]
async fn expired_token_is_rejected() {
    let app = spawn_app().await;
    let mut claims = valid_claims(&app);
    let past = chrono::Utc::now().timestamp() - 3600;
    claims["iat"] = (past - 3600).into();
    claims["exp"] = past.into();

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID))).await;
}

#[tokio::test]
async fn token_for_another_client_is_rejected() {
    let app = spawn_app().await;
    let mut claims = valid_claims(&app);
    claims["aud"] = "some-other-client".into();

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID))).await;
}

#[tokio::test]
async fn token_from_another_issuer_is_rejected() {
    let app = spawn_app().await;
    let mut claims = valid_claims(&app);
    claims["iss"] = "https://cognito-idp.eu-test-1.amazonaws.com/another-pool".into();

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID))).await;
}

#[tokio::test]
async fn access_token_is_rejected() {
    let app = spawn_app().await;
    let mut claims = valid_claims(&app);
    claims["token_use"] = "access".into();

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID))).await;
}

#[tokio::test]
async fn token_without_exp_is_rejected() {
    let app = spawn_app().await;
    let mut claims = valid_claims(&app);
    claims.as_object_mut().unwrap().remove("exp");

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID))).await;
}

#[tokio::test]
async fn token_with_non_uuid_subject_is_rejected() {
    let app = spawn_app().await;
    let claims = app.id_token_claims("not-a-uuid");

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID))).await;
}

#[tokio::test]
async fn token_signed_with_untrusted_key_is_rejected() {
    let app = spawn_app().await;
    let claims = valid_claims(&app);

    assert_rejected(
        &app,
        sign_token(&claims, UNTRUSTED_SIGNING_KEY, Some(TEST_KID)),
    )
    .await;
}

#[tokio::test]
async fn token_without_kid_is_rejected() {
    let app = spawn_app().await;
    let claims = valid_claims(&app);

    assert_rejected(&app, sign_token(&claims, TEST_SIGNING_KEY, None)).await;
}

#[tokio::test]
async fn token_with_unknown_kid_is_rejected() {
    let app = spawn_app().await;
    let claims = valid_claims(&app);

    assert_rejected(
        &app,
        sign_token(&claims, TEST_SIGNING_KEY, Some("unknown-kid")),
    )
    .await;
}

#[tokio::test]
async fn hs256_token_is_rejected() {
    let app = spawn_app().await;
    let claims = valid_claims(&app);
    let mut header = Header::new(jsonwebtoken::Algorithm::HS256);
    header.kid = Some(TEST_KID.to_string());
    // Algorithm-confusion attempt: an HMAC token keyed with public material.
    let token = encode(
        &header,
        &claims,
        &EncodingKey::from_secret(include_bytes!("../fixtures/jwks.json")),
    )
    .unwrap();

    assert_rejected(&app, token).await;
}

#[tokio::test]
async fn jwks_is_fetched_once_and_cached() {
    let app = spawn_app().await;

    for _ in 0..3 {
        let response = app.get_user_me(Some(app.get_test_user_token().await)).await;
        assert_eq!(response.status().as_u16(), 200);
    }

    assert_eq!(jwks_fetch_count(&app).await, 1);
}

#[tokio::test]
async fn unknown_kids_do_not_trigger_repeated_jwks_fetches() {
    let app = spawn_app().await;
    let claims = valid_claims(&app);

    for i in 0..3 {
        let token = sign_token(&claims, TEST_SIGNING_KEY, Some(&format!("unknown-{i}")));
        assert_rejected(&app, token).await;
    }

    assert_eq!(jwks_fetch_count(&app).await, 1);
}

#[tokio::test]
async fn concurrent_requests_wait_for_the_initial_jwks_fetch() {
    let app = spawn_app().await;
    app.jwks_server.reset().await;
    Mock::given(path("/.well-known/jwks.json"))
        .respond_with(jwks_response().set_delay(Duration::from_millis(500)))
        .mount(&app.jwks_server)
        .await;
    let token = app.get_test_user_token().await;

    let (a, b, c) = tokio::join!(
        app.get_user_me(Some(token.clone())),
        app.get_user_me(Some(token.clone())),
        app.get_user_me(Some(token.clone())),
    );

    for response in [a, b, c] {
        assert_eq!(response.status().as_u16(), 200);
    }
    assert_eq!(jwks_fetch_count(&app).await, 1);
}

#[tokio::test]
async fn failed_jwks_fetch_is_retried_shortly_after() {
    let app = spawn_app().await;
    app.jwks_server.reset().await;
    Mock::given(path("/.well-known/jwks.json"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&app.jwks_server)
        .await;
    Mock::given(path("/.well-known/jwks.json"))
        .respond_with(jwks_response())
        .mount(&app.jwks_server)
        .await;
    let token = app.get_test_user_token().await;

    assert_rejected(&app, token.clone()).await;

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let response = app.get_user_me(Some(token)).await;
    assert_eq!(response.status().as_u16(), 200);
}

#[tokio::test]
async fn optional_auth_endpoint_treats_invalid_token_as_anonymous() {
    let app = spawn_app().await;
    let pattern_ids = app
        .create_test_patterns(&app.test_user.user_id, 1, Some(false))
        .await;
    let mut claims = valid_claims(&app);
    claims["aud"] = "some-other-client".into();
    let bad_token = sign_token(&claims, TEST_SIGNING_KEY, Some(TEST_KID));

    let response = app
        .get_pattern_tb303(&pattern_ids[0], Some(bad_token))
        .await;
    assert_eq!(response.status().as_u16(), 404);

    let response = app
        .get_pattern_tb303(&pattern_ids[0], Some(app.get_test_user_token().await))
        .await;
    assert_eq!(response.status().as_u16(), 200);
}
