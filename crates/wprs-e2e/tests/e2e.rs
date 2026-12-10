//! WPRS End-to-End Regression Test Harness runner.
//!
//! Run all suites:
//!   cargo test -p wprs-e2e
//!
//! Run specific suite(s):
//!   cargo test -p wprs-e2e -- core
//!   cargo test -p wprs-e2e -- commerce cf
//!   cargo test -p wprs-e2e -- security-regressions

mod suites {
    pub mod admin;
    pub mod auth;
    pub mod cf;
    pub mod commerce;
    pub mod core;
    pub mod dropins;
    pub mod rest;
    pub mod security;
    pub mod security_regressions;
    pub mod smtp;
    pub mod updater;
    pub mod xmlrpc;
}

use std::env;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::Semaphore;
use wprs_e2e::harness::locate_wprs_binary;
use wprs_e2e::{SuiteContext, SuiteDef, SuiteOutcome};

fn all_suites() -> Vec<SuiteDef> {
    vec![
        SuiteDef {
            name: "core",
            aliases: &["frontend", "themes", "feeds"],
            description: "Core Frontend, Themes, Feeds, Sitemaps, oEmbed & Static Assets",
            run: |ctx| Box::pin(suites::core::run(ctx)),
        },
        SuiteDef {
            name: "auth",
            aliases: &["sessions", "multisite"],
            description: "Core Auth, Sessions, Password Reset, App Passwords, Roles & Multisite",
            run: |ctx| Box::pin(suites::auth::run(ctx)),
        },
        SuiteDef {
            name: "admin",
            aliases: &["wp-admin", "ajax"],
            description: "Core WP-Admin Screens, Form+Nonce CRUD, admin-ajax, admin-post & Media",
            run: |ctx| Box::pin(suites::admin::run(ctx)),
        },
        SuiteDef {
            name: "rest",
            aliases: &["wp-json", "rest-api"],
            description: "Core WordPress REST API (/wp-json/wp/v2/*), Discovery, Batch, CORS & Auth",
            run: |ctx| Box::pin(suites::rest::run(ctx)),
        },
        SuiteDef {
            name: "xmlrpc",
            aliases: &["xml-rpc"],
            description: "XML-RPC (posts, terms, comments, pingback SSRF, multicall & rate-limit)",
            run: |ctx| Box::pin(suites::xmlrpc::run(ctx)),
        },
        SuiteDef {
            name: "commerce",
            aliases: &["wprs-commerce", "woo", "store"],
            description: "wprs-commerce Storefront, Store API, WC REST v3, Admin, CSV, Downloads & Payments",
            run: |ctx| Box::pin(suites::commerce::run(ctx)),
        },
        SuiteDef {
            name: "cf",
            aliases: &["wprs-cf", "acf", "custom-fields"],
            description: "wprs-cf Field Group Builder, Meta Box, Block Bindings, Shortcodes & REST",
            run: |ctx| Box::pin(suites::cf::run(ctx)),
        },
        SuiteDef {
            name: "security",
            aliases: &["wprs-security"],
            description: "wprs-security Headers, Brute-Force Lockout/Unlock, Author Enum, XML-RPC & Slug",
            run: |ctx| Box::pin(suites::security::run(ctx)),
        },
        SuiteDef {
            name: "smtp",
            aliases: &["wprs-smtp", "mail", "wp-mail-smtp"],
            description: "wprs-smtp Admin UI, Cloudflare/REST Redaction, SSRF Guards, Logs, Failover & CLI",
            run: |ctx| Box::pin(suites::smtp::run(ctx)),
        },
        SuiteDef {
            name: "dropins",
            aliases: &["wasm", "extensions"],
            description: "Drop-In Extensions (WASM + MiniJinja), ZIP Upload, Rehydration & Sandbox Guards",
            run: |ctx| Box::pin(suites::dropins::run(ctx)),
        },
        SuiteDef {
            name: "updater",
            aliases: &["wprs-update", "updates"],
            description: "Self-Updater (update-core.php, Ed25519 Manifest Checks & Deploy Hook)",
            run: |ctx| Box::pin(suites::updater::run(ctx)),
        },
        SuiteDef {
            name: "security-regressions",
            aliases: &["security_regressions", "regressions", "sec"],
            description: "Dedicated Live-HTTP Security Regression Suite (13 Audit Vulnerability Classes)",
            run: |ctx| Box::pin(suites::security_regressions::run(ctx)),
        },
    ]
}

fn normalize_filter(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace('_', "-")
}

fn matches_filter(suite: &SuiteDef, filter: &str) -> bool {
    let f = normalize_filter(filter);
    let name = normalize_filter(suite.name);
    if name == f || name.contains(&f) {
        return true;
    }
    suite.aliases.iter().any(|a| {
        let an = normalize_filter(a);
        an == f || an.contains(&f)
    })
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let mut list_only = false;
    let mut exact = false;
    let mut filters: Vec<String> = Vec::new();
    let mut concurrency: usize = env::var("WPRS_E2E_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4)
        .max(1);

    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        match arg.as_str() {
            "--list" => list_only = true,
            "--exact" => exact = true,
            "--nocapture" | "--show-output" | "--quiet" | "-q" | "--ignored"
            | "--include-ignored" => {}
            "--test-threads" => {
                if let Some(next) = raw_args.get(i + 1)
                    && let Ok(n) = next.parse::<usize>()
                {
                    concurrency = n.max(1);
                    i += 1;
                }
            }
            s if s.starts_with("--test-threads=") => {
                if let Ok(n) = s.trim_start_matches("--test-threads=").parse::<usize>() {
                    concurrency = n.max(1);
                }
            }
            "--format" | "--color" | "--skip" => {
                i += 1; // skip value
            }
            s if s.starts_with("--") => {}
            other => filters.push(other.to_string()),
        }
        i += 1;
    }

    let suites = all_suites();
    let selected: Vec<SuiteDef> = if filters.is_empty() {
        suites
    } else {
        suites
            .into_iter()
            .filter(|suite| {
                filters.iter().any(|f| {
                    if exact {
                        normalize_filter(suite.name) == normalize_filter(f)
                    } else {
                        matches_filter(suite, f)
                    }
                })
            })
            .collect()
    };

    if list_only {
        for s in &selected {
            println!("{}: test", s.name);
        }
        return ExitCode::SUCCESS;
    }

    if selected.is_empty() {
        eprintln!(
            "No E2E suites matched filters {:?}. Available suites: core, auth, admin, rest, xmlrpc, commerce, cf, security, smtp, dropins, updater, security-regressions",
            filters
        );
        return ExitCode::FAILURE;
    }

    let binary = match locate_wprs_binary() {
        Ok(b) => b,
        Err(msg) => {
            eprintln!("ERROR: {msg}");
            return ExitCode::FAILURE;
        }
    };

    println!(
        "\nWPRS E2E Regression Harness — running {} suite(s) against {} (concurrency={})\n",
        selected.len(),
        binary.display(),
        concurrency
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    let wall_start = Instant::now();
    let outcomes = rt.block_on(async move {
        let sem = Arc::new(Semaphore::new(concurrency));
        let mut handles = Vec::with_capacity(selected.len());
        for suite in selected {
            let permit_sem = sem.clone();
            handles.push(tokio::spawn(async move {
                let _permit = permit_sem.acquire().await.expect("semaphore");
                let start = Instant::now();
                let ctx = SuiteContext::new(suite.name);
                let res = (suite.run)(&ctx).await;
                let elapsed = start.elapsed();
                let checks_passed = ctx.check_count();
                let outcome = SuiteOutcome {
                    name: suite.name.to_string(),
                    description: suite.description.to_string(),
                    checks_passed,
                    elapsed,
                    error: res.err(),
                };
                if outcome.error.is_none() {
                    println!(
                        "  [PASS] {:<22} ({:>2} checks, {:>5.2}s) — {}",
                        outcome.name,
                        outcome.checks_passed,
                        outcome.elapsed.as_secs_f64(),
                        outcome.description
                    );
                } else {
                    println!(
                        "  [FAIL] {:<22} ({:>2} checks passed before failure, {:>5.2}s) — {}",
                        outcome.name,
                        outcome.checks_passed,
                        outcome.elapsed.as_secs_f64(),
                        outcome.description
                    );
                }
                outcome
            }));
        }

        let mut results = Vec::with_capacity(handles.len());
        for h in handles {
            match h.await {
                Ok(o) => results.push(o),
                Err(join_err) => results.push(SuiteOutcome {
                    name: "panic".to_string(),
                    description: "Suite task panicked".to_string(),
                    checks_passed: 0,
                    elapsed: Default::default(),
                    error: Some(format!("task panic: {join_err}")),
                }),
            }
        }
        results
    });

    let wall_elapsed = wall_start.elapsed();
    let passed = outcomes.iter().filter(|o| o.error.is_none()).count();
    let failed = outcomes.len() - passed;
    let total_checks: usize = outcomes.iter().map(|o| o.checks_passed).sum();

    println!("\n{:=<78}", "");
    println!(
        "WPRS E2E Summary: {} passed, {} failed ({} total checks) in {:.2}s",
        passed,
        failed,
        total_checks,
        wall_elapsed.as_secs_f64()
    );
    println!("{:=<78}\n", "");

    if failed > 0 {
        for o in outcomes.iter().filter(|o| o.error.is_some()) {
            eprintln!("--- FAILURE: {} ---", o.name);
            if let Some(err) = &o.error {
                eprintln!("{err}");
            }
            eprintln!();
        }
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
