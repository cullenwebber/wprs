//! wp-cron.php: the no-cache headers, the early exit for form posts, then
//! the due events under the `doing_cron` lock (wprs_rest::wp_cron). Also the
//! in-process scheduler that replaces spawn_cron's loopback request.
use crate::Ctx;
use wprs_feeds::Response;
use wprs_php::{Key, Value};

type Result<T> = std::result::Result<T, String>;

/// microtime( true ) for this request.
pub(crate) fn microtime() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn response() -> Response {
    Response {
        status: 200,
        headers: vec![
            ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
            (
                "Cache-Control".into(),
                "no-cache, must-revalidate, max-age=0".into(),
            ),
            ("Content-Type".into(), "text/html; charset=UTF-8".into()),
        ],
        body: Vec::new(),
    }
}

/// `! empty( $_POST )`: a form body with at least one field.
fn has_post_fields(ctx: &Ctx) -> Result<bool> {
    if ctx.method != "POST" {
        return Ok(false);
    }
    let content_type = ctx
        .rest_body
        .1
        .as_ref()
        .and_then(|v| {
            v.split(|b| *b == b';')
                .next()
                .map(|v| v.trim_ascii().to_ascii_lowercase())
        })
        .unwrap_or_default();
    if content_type == b"application/x-www-form-urlencoded" {
        return Ok(wprs_php::functions::parse_str(&ctx.rest_body.0)
            .is_none_or(|fields| !fields.is_empty()));
    }
    if content_type.starts_with(b"multipart/form-data") {
        return Err("wp-cron.php behavior is not implemented: multipart bodies".into());
    }
    Ok(false)
}

fn run_plugin_cron_tasks(ctx: &mut Ctx, enforce_lock: bool) -> Result<()> {
    use std::sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};

    if ctx.plugin_extensions.cron_tasks.is_empty() {
        return Ok(());
    }

    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    static LAST_RUN: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

    if enforce_lock {
        let last_lock = LAST_RUN.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = last_lock.lock()
            && let Some(prev) = *guard
            && prev.elapsed() < Duration::from_secs(60)
        {
            return Ok(());
        }
    }

    if IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok(());
    }
    struct ResetGuard;
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            IN_FLIGHT.store(false, Ordering::Release);
        }
    }
    let _guard = ResetGuard;

    if enforce_lock {
        // Also enforce a cross-process 60s transient lock matching WP_CRON_LOCK_TIMEOUT.
        let now = microtime();
        let locked = wprs_options::transients::get(ctx, "wprs_doing_plugin_cron")
            .ok()
            .and_then(|v| match v {
                Value::String(bytes) => std::str::from_utf8(&bytes).ok()?.parse::<f64>().ok(),
                Value::Int(n) => Some(n as f64),
                Value::Float(f) => Some(f),
                _ => None,
            })
            .is_some_and(|ts| ts + 60.0 > now);
        if locked {
            return Ok(());
        }
        let _ = wprs_options::transients::set(
            ctx,
            "wprs_doing_plugin_cron",
            Value::String(format!("{now:.6}").into_bytes()),
            &Value::Int(60),
        );
        if let Ok(mut guard) = LAST_RUN.get_or_init(|| Mutex::new(None)).lock() {
            *guard = Some(Instant::now());
        }
    }

    let tasks = ctx.plugin_extensions.cron_tasks.clone();
    for task in tasks {
        if let Err(err) = (task.handler)(ctx) {
            tracing::warn!(task = %task.name, %err, "Plugin cron task failed");
        }
    }
    Ok(())
}

pub fn serve(ctx: &mut Ctx, query: &str) -> Result<Option<Response>> {
    if has_post_fields(ctx)? {
        return Ok(Some(response()));
    }
    let Some(get) = wprs_php::functions::parse_str(query.as_bytes()) else {
        return Err("wp-cron.php behavior is not implemented: array query arguments".into());
    };
    let doing = get
        .get(&Key::from_bytes(b"doing_wp_cron".to_vec()))
        .cloned();
    if matches!(doing, Some(Value::Array(_))) {
        return Err("wp-cron.php behavior is not implemented: an array doing_wp_cron".into());
    }
    wprs_rest::wp_cron(ctx, doing.as_ref(), microtime()).map_err(|e| e.to_string())?;
    run_plugin_cron_tasks(ctx, true)?;
    Ok(Some(response()))
}

/// A request-less context for work the server does on its own: a GET with
/// no cookies, body or client headers, logged out.
fn background_ctx(state: &crate::Boot) -> Result<Ctx> {
    let connection = state.database.connection().map_err(|e| e.to_string())?;
    Ok(Ctx {
        request_uri: b"/wp-cron.php".to_vec(),
        ..Ctx::booted(state, "GET", connection)
    })
}

/// How often the scheduler looks for due events: WP_CRON_LOCK_TIMEOUT, the
/// most often spawn_cron() fires on a busy site.
const SCHEDULER_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// The in-process scheduler (SPEC section 6.16): instead of spawn_cron()'s
/// loopback request on page loads, run wp-cron.php's work once a minute on a
/// request worker, so events run on time without traffic. Runs never
/// overlap; the `doing_cron` lock still guards against external wp-cron.php
/// requests. A refusal is logged once until the outcome changes.
pub fn spawn_scheduler(boot: std::sync::Arc<crate::Boot>) {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(SCHEDULER_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last: Option<String> = None;
        loop {
            ticks.tick().await;
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let state = std::sync::Arc::clone(&boot);
            boot.workers.spawn(move || {
                let outcome = background_ctx(&state).and_then(|mut ctx| {
                    let _ = ctx.load_active_plugins();
                    let cron = wprs_rest::wp_cron(&mut ctx, None, microtime())
                        .map_err(|e| e.to_string())
                        .and_then(|()| run_plugin_cron_tasks(&mut ctx, false));
                    // wprs's daily update check and automatic updates
                    // (ADR 0020). Not a WordPress cron event: the `cron`
                    // option is untouched, and it is inert without a feed.
                    crate::updater::scheduled(&mut ctx);
                    cron
                });
                let _ = sender.send(outcome.err());
            });
            let Ok(outcome) = receiver.await else {
                continue;
            };
            if outcome != last {
                match &outcome {
                    Some(error) => tracing::warn!(%error, "Scheduled events were not run"),
                    None if last.is_some() => tracing::info!("Scheduled events run again"),
                    None => {}
                }
                last = outcome;
            }
        }
    });
}
