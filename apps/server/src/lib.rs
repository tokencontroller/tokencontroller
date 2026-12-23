//! The Token Controller service (ADR 0002): one program that serves the API,
//! receives telemetry, runs the background jobs and serves the web app, with
//! all state in one Postgres database. The organization's state is an
//! append-only event log (ADR 0022) that the core crate folds into every
//! figure; the [`events`] module is the one way in to it.
//!
//! The Enterprise plan build links this library and passes its own
//! [`Extension`] to [`serve_with`], with its own routes; the open build
//! passes `NoExtension` to [`serve`]. A build that adds its own API areas
//! uses [`serve_with_additions`] and the plug-in points in [`hooks`].
//!
//! Each area of the product has its own module folder, listed in [`api`].
//! See the layout table in the repository README for who owns which.

pub mod api;
pub mod change;
pub mod config;
pub mod dates;
pub mod error;
pub mod hooks;
pub mod mail;
pub mod state;

pub mod bills;
pub mod contracts;
pub mod cutoff;
pub mod events;
pub mod grants;
pub mod ingest;
pub mod integrations;
pub mod jobs;
pub mod mcp;
pub mod messages;
pub mod organizations;
pub mod plans;
pub mod price_table;
pub mod reports;
pub mod seed;
pub mod sign_in;
pub mod splits;
pub mod status;
pub mod submissions;
pub mod tags;
pub mod web;

use std::io::IsTerminal as _;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::Context as _;
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokencontroller_core::Extension;

pub use api::{openapi_json, openapi_json_with, router, router_with};
pub use config::Config;
pub use state::AppState;

/// The memory allocator of every program built on this library. An
/// organization's log is folded for each request and dropped again; the
/// system's allocator keeps that memory for the process, so one busy minute
/// set the size for good. This one gives it back.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The address the service listens on inside its container.
pub const LISTEN_ADDRESS: &str = "0.0.0.0:8080";

/// Every migration in `migrations/`, applied in order when the service starts
/// (ADR 0005).
///
/// A database may hold migrations that are no longer here: those of the
/// hosted service's billing and customer relations, which left this repo
/// (ADR 0020). The migrator passes over them, so such a database still
/// starts. It still refuses a migration here that was changed after it ran.
pub static MIGRATOR: LazyLock<sqlx::migrate::Migrator> = LazyLock::new(|| {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    migrator
});

/// Starts the service: reads the configuration, connects to Postgres,
/// applies migrations and serves HTTP until the process is asked to stop.
///
/// # Errors
///
/// Fails if the configuration is incomplete, Postgres cannot be reached, a
/// migration fails or the port is taken.
pub async fn serve(extension: Arc<dyn Extension>) -> anyhow::Result<()> {
    serve_with(extension, |_state| async { Ok(axum::Router::new()) }).await
}

/// What a build adds to the service once the database is ready: API routes
/// under `/api/v1`, which get the same request IDs, logs and OpenAPI
/// document as the service's own, and other routes next to them.
pub struct Additions {
    /// Routes relative to `/api/v1`.
    pub api: utoipa_axum::router::OpenApiRouter<AppState>,
    /// Routes outside `/api/v1`, such as `/scim/v2`.
    pub routes: axum::Router,
}

/// Like [`serve`], and also serves the routes `extra_routes` returns. The
/// Enterprise plan build uses it to add its own endpoints (OIDC, SCIM) next
/// to the open ones; it gets the shared state after migrations ran, so it can
/// apply its own migrations to the same database first.
///
/// # Errors
///
/// As [`serve`], or whatever `extra_routes` returns.
pub async fn serve_with<F, Fut>(
    extension: Arc<dyn Extension>,
    extra_routes: F,
) -> anyhow::Result<()>
where
    F: FnOnce(AppState) -> Fut,
    Fut: Future<Output = anyhow::Result<axum::Router>>,
{
    serve_with_additions(
        extension,
        Arc::new(hooks::NoHooks),
        move |state| async move {
            Ok(Additions {
                api: utoipa_axum::router::OpenApiRouter::new(),
                routes: extra_routes(state).await?,
            })
        },
    )
    .await
}

/// Like [`serve_with`], with the build's own plug-in points (`hooks`) and API
/// routes. `additions` gets the shared state after the service's migrations
/// ran, so it can apply its own migrations and start its own background work
/// first.
///
/// # Errors
///
/// As [`serve`], or whatever `additions` returns.
pub async fn serve_with_additions<F, Fut>(
    extension: Arc<dyn Extension>,
    hooks: Arc<dyn hooks::ServiceHooks>,
    additions: F,
) -> anyhow::Result<()>
where
    F: FnOnce(AppState) -> Fut,
    Fut: Future<Output = anyhow::Result<Additions>>,
{
    let _sentry = init_error_reports();
    init_tracing();
    let config = Config::from_env()?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        edition = extension.edition(),
        public_url = %config.public_url,
        "starting Token Controller"
    );

    let db = connect_and_migrate(&config.database_url).await?;

    let state = AppState::new(db, config, extension).with_hooks(hooks);
    price_table::load(&state).await?;
    jobs::start(state.clone());
    events::cache::start(state.clone());
    let added = additions(state.clone()).await?;
    let app = router_with(state, added.api).merge(added.routes);

    let listener = tokio::net::TcpListener::bind(LISTEN_ADDRESS)
        .await
        .with_context(|| format!("could not listen on {LISTEN_ADDRESS}"))?;
    tracing::info!(address = LISTEN_ADDRESS, "listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("the HTTP server stopped")?;
    tracing::info!("stopped");
    Ok(())
}

/// Loads the example organization into the database at `DATABASE_URL`,
/// after applying migrations, then returns. Staging runs this after every
/// reset; it can run more than once.
///
/// # Errors
///
/// Fails if `DATABASE_URL` is not set, Postgres cannot be reached, or a
/// migration or the seed data fails.
pub async fn seed() -> anyhow::Result<()> {
    init_tracing();
    let database_url = std::env::var("DATABASE_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .ok_or(config::ConfigError::Missing("DATABASE_URL"))?;
    let db = connect_and_migrate(&database_url).await?;
    seed::load(&db).await?;
    db.close().await;
    Ok(())
}

/// A sign-in link for a member, or a link that creates the organization of
/// an address that signed up in the last day, for instances whose mail does
/// not work and for screenshots on staging. Needs the same settings as the
/// service.
///
/// # Errors
///
/// Fails if the configuration is incomplete, Postgres cannot be reached, or
/// the address belongs to no member and has no recent sign-up.
pub async fn sign_in_link(email: &str) -> anyhow::Result<String> {
    // No log output: the link is the only thing on stdout, so scripts can
    // read it.
    let config = Config::from_env()?;
    let db = connect_and_migrate(&config.database_url).await?;
    let link = sign_in::link_for_member(&db, &config, email).await?;
    db.close().await;
    Ok(link)
}

/// Runs one background job now and waits for it, such as `exchange-rates`
/// after a company certificate authority was set. Needs the same settings
/// as the service.
///
/// # Errors
///
/// Fails if the configuration is incomplete, Postgres cannot be reached,
/// the name is not a job of this instance, or the job fails.
pub async fn run_job(name: &str) -> anyhow::Result<String> {
    let config = Config::from_env()?;
    let db = connect_and_migrate(&config.database_url).await?;
    let state = AppState::new(
        db.clone(),
        config,
        Arc::new(tokencontroller_core::NoExtension),
    );
    let result = jobs::run_now(&state, name).await;
    db.close().await;
    result
}

/// Reads an organization's stored telemetry again with this version of
/// the reader, after a release that reads more of it. Needs the same
/// settings as the service.
///
/// # Errors
///
/// Fails if the configuration is incomplete, the id is not a uuid,
/// Postgres cannot be reached, or the re-read fails.
pub async fn reread(organization: &str) -> anyhow::Result<ingest::received::Reread> {
    let organization_id: uuid::Uuid = organization
        .parse()
        .context("the organization id is not a uuid")?;
    let config = Config::from_env()?;
    let db = connect_and_migrate(&config.database_url).await?;
    let state = AppState::new(
        db.clone(),
        config,
        Arc::new(tokencontroller_core::NoExtension),
    );
    let done = ingest::received::reread(&state, organization_id)
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    db.close().await;
    Ok(done)
}

async fn connect_and_migrate(database_url: &str) -> anyhow::Result<PgPool> {
    let db = connect(database_url).await?;
    MIGRATOR
        .run(&db)
        .await
        .context("could not apply database migrations")?;
    tracing::info!("database migrations applied");
    Ok(db)
}

/// Connects to Postgres, waiting up to a minute for it to come up, so the
/// service and the database can start together with Docker Compose. Opens at
/// most `TC_DATABASE_POOL_SIZE` connections, so several copies of the service
/// fit under the database's connection limit.
async fn connect(database_url: &str) -> anyhow::Result<PgPool> {
    const ATTEMPTS: u32 = 30;
    const PAUSE: Duration = Duration::from_secs(2);

    let pool_size = config::database_pool_size(|name| std::env::var(name).ok())?;
    tracing::info!(pool_size, "database pool size");
    let mut attempt: u32 = 1;
    loop {
        match PgPoolOptions::new()
            .max_connections(pool_size)
            .acquire_timeout(Duration::from_secs(5))
            .connect(database_url)
            .await
        {
            Ok(pool) => return Ok(pool),
            Err(error) if attempt < ATTEMPTS => {
                tracing::warn!(attempt, %error, "Postgres is not reachable yet, trying again");
                tokio::time::sleep(PAUSE).await;
                attempt = attempt.saturating_add(1);
            }
            Err(error) => {
                return Err(error).context("could not connect to Postgres at DATABASE_URL");
            }
        }
    }
}

/// Starts error reporting to Sentry when `SENTRY_DSN` is set, with
/// `SENTRY_ENVIRONMENT` (such as `production` or `staging`) as the
/// environment. Without the variable the service reports nowhere, so a
/// self-hosted install sends nothing unless its operator asks for it. Only
/// errors go: no request bodies, no user data (`send_default_pii` stays off),
/// no tracing or performance samples. The guard must live as long as the
/// service, so the caller keeps it.
fn init_error_reports() -> Option<sentry::ClientInitGuard> {
    let dsn = std::env::var("SENTRY_DSN")
        .ok()
        .filter(|dsn| !dsn.trim().is_empty())?;
    let environment = std::env::var("SENTRY_ENVIRONMENT")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .map(std::borrow::Cow::Owned);
    let mut options = sentry::ClientOptions::new()
        .dsn(&dsn)
        .send_default_pii(false)
        .traces_sample_rate(0.0)
        .attach_stacktrace(true);
    options.release = Some(concat!("tokencontroller@", env!("CARGO_PKG_VERSION")).into());
    options.environment = environment;
    Some(sentry::init(options))
}

/// The target of log lines that must stay in the service's own log, such
/// as one that carries a live sign-in link: the Sentry layer drops them, so
/// they never become breadcrumbs.
pub const LOG_ONLY: &str = "tokencontroller::log_only";

/// What Sentry makes of a log event: nothing for [`LOG_ONLY`], else
/// Sentry's default (reports for `error!`, breadcrumbs for `warn!` and
/// `info!`).
#[must_use]
pub fn sentry_event_filter(
    metadata: &tracing::Metadata<'_>,
) -> sentry::integrations::tracing::EventFilter {
    if metadata.target() == LOG_ONLY {
        sentry::integrations::tracing::EventFilter::Ignore
    } else {
        sentry::integrations::tracing::default_event_filter(metadata)
    }
}

fn init_tracing() {
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let stdout = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_ansi(std::io::stdout().is_terminal());
    // `error!` events become Sentry reports, `warn!` and above breadcrumbs;
    // without a DSN the layer does nothing.
    let reports = sentry::integrations::tracing::layer().event_filter(sentry_event_filter);
    // A second call (in tests) keeps the first subscriber.
    let _already_set = tracing_subscriber::registry()
        .with(filter)
        .with(stdout)
        .with(reports)
        .try_init();
}

async fn shutdown_signal() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(%error, "could not listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "could not listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = interrupt => {},
        () = terminate => {},
    }
    tracing::info!("stopping");
}
