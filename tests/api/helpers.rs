use acid::configuration::{get_configuration, CognitoSettings, DatabaseSettings, S3Settings};
use acid::startup::{get_connection_pool, Application};
use acid::telemetry::{get_subscriber, init_subscriber};
use dotenvy::dotenv;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use once_cell::sync::Lazy;
use secrecy::Secret;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

// Ensure that the `tracing` stack is only initialised once using `once_cell`
static TRACING: Lazy<()> = Lazy::new(|| {
    let default_filter_level = "info".to_string();
    let subscriber_name = "test".to_string();

    if std::env::var("TEST_LOG").is_ok() {
        let subscriber = get_subscriber(subscriber_name, default_filter_level, std::io::stdout);
        init_subscriber(subscriber);
    } else {
        let subscriber = get_subscriber(subscriber_name, default_filter_level, std::io::sink);
        init_subscriber(subscriber);
    };
});

pub const TEST_KID: &str = "test-key-1";
pub const TEST_SIGNING_KEY: &[u8] = include_bytes!("../fixtures/test_signing_key.pem");
/// A valid RSA key that is not published in the JWKS: tokens signed with it must be rejected.
pub const UNTRUSTED_SIGNING_KEY: &[u8] = include_bytes!("../fixtures/untrusted_signing_key.pem");
const TEST_JWKS: &str = include_str!("../fixtures/jwks.json");

const TEST_COGNITO_REGION: &str = "eu-test-1";
const TEST_USER_POOL_ID: &str = "eu-test-1_TestPool";
const TEST_USER_POOL_CLIENT_ID: &str = "test-client-id";

pub struct TestUser {
    pub user_id: Uuid,
    pub username: String,
}

pub fn jwks_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(TEST_JWKS, "application/json")
}

pub fn sign_token(claims: &serde_json::Value, key_pem: &[u8], kid: Option<&str>) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = kid.map(str::to_string);
    let key = EncodingKey::from_rsa_pem(key_pem).expect("Invalid test signing key");
    encode(&header, claims, &key).expect("Failed to sign test token")
}

pub struct TestApp {
    pub address: String,
    pub db_pool: PgPool,
    pub api_client: reqwest::Client,
    pub cognito: CognitoSettings,
    pub s3: S3Settings,
    pub test_user: TestUser,
    pub jwks_server: MockServer,
}

impl TestApp {
    pub async fn post_patterns_tb303(
        &self,
        body: String,
        token: Option<String>,
    ) -> reqwest::Response {
        let request = self
            .api_client
            .post(format!("{}/v1/patterns/tb303", &self.address))
            .header("Content-Type", "application/json");

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request
            .body(body)
            .send()
            .await
            .expect("Failed to execute request.")
    }

    pub async fn get_patterns_tb303_random(&self) -> reqwest::Response {
        self.api_client
            .get(format!("{}/v1/patterns/tb303/random", &self.address))
            .send()
            .await
            .expect("Failed to execute request.")
    }

    pub async fn get_pattern_tb303(
        &self,
        pattern_id: &Uuid,
        token: Option<String>,
    ) -> reqwest::Response {
        let url = format!("{}/v1/patterns/tb303/{}", &self.address, pattern_id);

        let request = self.api_client.get(&url);

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request.send().await.expect("Failed to execute request.")
    }

    pub async fn list_patterns_tb303(&self, token: Option<String>) -> reqwest::Response {
        let request = self
            .api_client
            .get(format!("{}/v1/patterns/tb303", &self.address))
            .header("Content-Type", "application/json");

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request.send().await.expect("Failed to execute request.")
    }

    pub async fn list_public_patterns_tb303(
        &self,
        limit: Option<i64>,
        offset: Option<i64>,
        order: Option<&str>,
    ) -> reqwest::Response {
        let mut url = format!("{}/v1/patterns/tb303/public", &self.address);

        let mut params: Vec<String> = vec![];
        if let Some(l) = limit {
            params.push(format!("limit={l}"));
        }
        if let Some(o) = offset {
            params.push(format!("offset={o}"));
        }
        if let Some(ord) = order {
            params.push(format!("order={ord}"));
        }
        if !params.is_empty() {
            url = format!("{}?{}", url, params.join("&"));
        }

        self.api_client
            .get(url)
            .header("Content-Type", "application/json")
            .send()
            .await
            .expect("Failed to execute request.")
    }

    pub async fn delete_pattern_tb303(
        &self,
        pattern_id: &Uuid,
        token: Option<String>,
    ) -> reqwest::Response {
        let url = format!("{}/v1/patterns/tb303/{}", &self.address, pattern_id);

        let request = self.api_client.delete(&url);

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request.send().await.expect("Failed to execute request.")
    }

    pub async fn put_pattern_tb303(
        &self,
        pattern_id: &Uuid,
        body: String,
        token: Option<String>,
    ) -> reqwest::Response {
        let url = format!("{}/v1/patterns/tb303/{}", &self.address, pattern_id);

        let request = self
            .api_client
            .put(&url)
            .header("Content-Type", "application/json");

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request
            .body(body)
            .send()
            .await
            .expect("Failed to execute request.")
    }

    pub async fn post_presign(&self, body: String, token: Option<String>) -> reqwest::Response {
        let request = self
            .api_client
            .post(format!("{}/v1/uploads/presign", &self.address))
            .header("Content-Type", "application/json");

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request
            .body(body)
            .send()
            .await
            .expect("Failed to execute request.")
    }

    pub async fn get_user_me(&self, token: Option<String>) -> reqwest::Response {
        let request = self
            .api_client
            .get(format!("{}/v1/users/me", &self.address));

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request.send().await.expect("Failed to execute request.")
    }

    pub async fn patch_user_me(&self, body: String, token: Option<String>) -> reqwest::Response {
        let request = self
            .api_client
            .patch(format!("{}/v1/users/me", &self.address))
            .header("Content-Type", "application/json");

        let request = if let Some(token) = token {
            request.header("Authorization", format!("Bearer {token}"))
        } else {
            request
        };

        request
            .body(body)
            .send()
            .await
            .expect("Failed to execute request.")
    }

    pub async fn get_presign_key(&self, token: &str, upload_type: &str) -> String {
        let body = serde_json::json!({
            "upload_type": upload_type,
            "content_type": "image/png",
            "content_length": 1024
        });

        let response = self
            .post_presign(body.to_string(), Some(token.to_string()))
            .await;
        let body: serde_json::Value = response.json().await.unwrap();

        body["key"].as_str().unwrap().to_string()
    }

    pub fn id_token_claims(&self, sub: &str) -> serde_json::Value {
        let now = chrono::Utc::now().timestamp();
        serde_json::json!({
            "sub": sub,
            "aud": self.cognito.user_pool_client_id,
            "iss": self.cognito.issuer(),
            "token_use": "id",
            "iat": now,
            "exp": now + 3600,
            "cognito:username": sub,
        })
    }

    pub fn token_for(&self, user_id: &Uuid) -> String {
        sign_token(
            &self.id_token_claims(&user_id.to_string()),
            TEST_SIGNING_KEY,
            Some(TEST_KID),
        )
    }

    pub async fn get_test_user_token(&self) -> String {
        self.token_for(&self.test_user.user_id)
    }

    pub async fn get_test_user_id(&self) -> Uuid {
        self.test_user.user_id
    }

    pub async fn get_test_username(&self) -> String {
        self.test_user.username.clone()
    }

    pub async fn create_test_user(&self, user_id: &Uuid) {
        sqlx::query("INSERT INTO users (user_id, username) VALUES ($1, $2) ON CONFLICT (user_id) DO NOTHING")
            .bind(user_id)
            .bind(user_id.to_string())
            .execute(&self.db_pool)
            .await
            .expect("Failed to create test user");
    }

    pub async fn create_test_patterns(
        &self,
        user_id: &Uuid,
        count: usize,
        is_public: Option<bool>,
    ) -> Vec<Uuid> {
        self.create_test_user(user_id).await;

        let mut pattern_ids = vec![];
        let public_status = is_public.unwrap_or(false);

        for i in 0..count {
            let pattern_id = Uuid::new_v4();
            sqlx::query!(
                r#"
                INSERT INTO patterns_tb303 (pattern_id, user_id, name, author, title, is_public, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                "#,
                pattern_id,
                user_id,
                format!("Pattern {}", i + 1),
                format!("Author {}", i + 1),
                format!("Pattern {}", i + 1),
                public_status,
                chrono::Utc::now(),
                chrono::Utc::now(),
            )
                .execute(&self.db_pool)
                .await
                .expect("Failed to create test pattern");

            pattern_ids.push(pattern_id);
        }

        pattern_ids
    }
}

pub async fn spawn_app() -> TestApp {
    Lazy::force(&TRACING);

    dotenv().ok();

    let jwks_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/.well-known/jwks.json"))
        .respond_with(jwks_response())
        .mount(&jwks_server)
        .await;

    // randomize configuration to ensure test isolation
    let configuration = {
        let mut c = get_configuration().expect("Failed to read configuration.");
        c.database.database_name = Uuid::new_v4().to_string();
        c.application.port = 0;
        // Use a fake endpoint for tests - presigned URLs will point here
        c.s3.endpoint_url = Some("http://localhost:4566".to_string());
        c.cognito = CognitoSettings {
            region: TEST_COGNITO_REGION.to_string(),
            user_pool_id: TEST_USER_POOL_ID.to_string(),
            user_pool_client_id: TEST_USER_POOL_CLIENT_ID.to_string(),
            issuer: Some(jwks_server.uri()),
        };
        c
    };

    let test_user = TestUser {
        user_id: Uuid::new_v4(),
        username: format!("test-user-{}", Uuid::new_v4().simple()),
    };

    configure_database(&configuration.database, &test_user).await;

    let application = Application::build(configuration.clone())
        .await
        .expect("Failed to build application.");
    let application_port = application.port();
    let _ = tokio::spawn(application.run_until_stopped());

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .cookie_store(true)
        .build()
        .unwrap();

    TestApp {
        address: format!("http://localhost:{application_port}"),
        db_pool: get_connection_pool(&configuration.database),
        api_client: client,
        cognito: configuration.cognito,
        s3: configuration.s3,
        test_user,
        jwks_server,
    }
}

async fn configure_database(config: &DatabaseSettings, test_user: &TestUser) -> PgPool {
    // create database
    let maintenance_settings = DatabaseSettings {
        database_name: "postgres".to_string(),
        username: "postgres".to_string(),
        password: Secret::new("password".to_string()),
        ..config.clone()
    };
    let mut connection = PgConnection::connect_with(&maintenance_settings.connect_options())
        .await
        .expect("Failed to connect to Postgres");
    connection
        .execute(format!(r#"CREATE DATABASE "{}";"#, config.database_name).as_str())
        .await
        .expect("Failed to create database.");

    // migrate database
    let connection_pool = PgPool::connect_with(config.connect_options())
        .await
        .expect("Failed to connect to Postgres.");
    sqlx::migrate!("./migrations")
        .run(&connection_pool)
        .await
        .expect("Failed to migrate the database");

    sqlx::query!("TRUNCATE TABLE steps_tb303, patterns_tb303, users RESTART IDENTITY CASCADE")
        .execute(&connection_pool)
        .await
        .expect("Failed to clean test database");

    sqlx::query!(
        "INSERT INTO users (user_id, username) VALUES ($1, $2)",
        test_user.user_id,
        test_user.username
    )
    .execute(&connection_pool)
    .await
    .expect("Failed to seed test user");

    connection_pool
}
