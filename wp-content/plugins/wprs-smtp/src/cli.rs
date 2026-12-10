//! `wprs wp smtp` WP-CLI commands.
//!
//! ```text
//! wprs wp smtp status [--format=<table|json>]
//! wprs wp smtp test [--to=<email>] [--plain]
//! wprs wp smtp logs list [--status=<sent|failed>] [--mailer=<slug>] [--search=<text>] [--limit=<n>] [--format=<table|json|csv>]
//! wprs wp smtp logs get <id> [--format=<table|json>]
//! wprs wp smtp logs resend <id> [--to=<emails>]
//! wprs wp smtp logs clear --yes
//! wprs wp smtp debug list [--type=<error|debug>] [--limit=<n>] [--format=<table|json>]
//! wprs wp smtp debug clear --yes
//! wprs wp smtp tasks list | run
//! ```

use crate::delivery;
use crate::mailers::defs::mailer_title;
use crate::reports;
use crate::settings;
use crate::store::{self, LogFilter};
use crate::tasks;
use serde_json::{Value as Json, json};
use std::sync::Arc;
use wprs_sdk::{
    CliArgs, CliOutcome, PluginHost, StructuredCliCommandRegistration,
    register_structured_cli_command,
};

const USAGE: &str = "usage: wp smtp status [--format=<format>]
   or: wp smtp test [--to=<email>] [--plain]
   or: wp smtp logs list [--status=<status>] [--mailer=<mailer>] [--search=<search>] [--limit=<limit>] [--format=<format>]
   or: wp smtp logs get <id> [--format=<format>]
   or: wp smtp logs resend <id> [--to=<emails>]
   or: wp smtp logs clear [--yes]
   or: wp smtp debug list [--type=<type>] [--limit=<limit>] [--format=<format>]
   or: wp smtp debug clear [--yes]
   or: wp smtp tasks list
   or: wp smtp tasks run

See 'wp help smtp <command>' for more information on a specific command.
";

/// Register `wp smtp`.
pub fn register<C: PluginHost + 'static>(cx: &mut C) {
    register_structured_cli_command(
        cx,
        StructuredCliCommandRegistration {
            name: "smtp".into(),
            description: "Manage WPRS Mail SMTP: status, test emails, email logs and debug events."
                .into(),
            handler: Arc::new(run::<C>),
        },
    );
}

/// WP-CLI `format_items( 'table', ... )`.
pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(i) {
                *w = (*w).max(cell.chars().count());
            }
        }
    }
    let border = format!(
        "+{}+\n",
        widths
            .iter()
            .map(|w| "-".repeat(w + 2))
            .collect::<Vec<_>>()
            .join("+")
    );
    let line = |cells: Vec<String>| {
        format!(
            "|{}|\n",
            cells
                .iter()
                .enumerate()
                .map(|(i, c)| format!(
                    " {}{} ",
                    c,
                    " ".repeat(widths[i].saturating_sub(c.chars().count()))
                ))
                .collect::<Vec<_>>()
                .join("|")
        )
    };
    let mut out = border.clone();
    out.push_str(&line(headers.iter().map(|h| (*h).to_owned()).collect()));
    out.push_str(&border);
    for row in rows {
        out.push_str(&line(row.clone()));
    }
    out.push_str(&border);
    out
}

fn csv(headers: &[&str], rows: &[Vec<String>]) -> String {
    let quote = |v: &str| {
        if v.contains([',', '"', '\n']) {
            format!("\"{}\"", v.replace('"', "\"\""))
        } else {
            v.to_owned()
        }
    };
    let mut out = headers.join(",");
    out.push('\n');
    for row in rows {
        out.push_str(&row.iter().map(|c| quote(c)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

fn one_line(value: &str, max: usize) -> String {
    let flat = value.replace(['\r', '\n'], " ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max - 1).collect::<String>())
    } else {
        flat
    }
}

fn format_rows(
    format: &str,
    headers: &[&str],
    rows: &[Vec<String>],
    json_items: Json,
) -> CliOutcome {
    match format {
        "json" => CliOutcome::success(format!("{json_items}\n")),
        "csv" => CliOutcome::success(csv(headers, rows)),
        "ids" => CliOutcome::success(format!(
            "{}\n",
            rows.iter()
                .filter_map(|r| r.first().cloned())
                .collect::<Vec<_>>()
                .join(" ")
        )),
        "table" => CliOutcome::success(table(headers, rows)),
        other => CliOutcome::error(format!("Invalid format: {other}")),
    }
}

/// Entry point for `wprs wp smtp ...`.
pub fn run<C: PluginHost>(cx: &mut C, args: &CliArgs) -> CliOutcome {
    let positional: Vec<&str> = args.positional.iter().map(String::as_str).collect();
    let format = args.get("format").unwrap_or("table").to_owned();
    match positional.as_slice() {
        [] | ["help"] => CliOutcome::success(USAGE),
        ["status"] => status(cx, &format),
        ["test"] => test(cx, args),
        ["logs", "list"] => logs_list(cx, args, &format),
        ["logs", "get", id] => logs_get(cx, id, &format),
        ["logs", "resend", id] => logs_resend(cx, id, args),
        ["logs", "clear"] => {
            if !args.flag("yes") {
                return CliOutcome::error(
                    "This permanently deletes every email log entry. Run again with --yes to confirm.",
                );
            }
            match store::clear_logs(cx) {
                Ok(n) => CliOutcome::success(format!("Success: Deleted {n} email log entries.\n")),
                Err(e) => CliOutcome::error(e),
            }
        }
        ["debug", "list"] => debug_list(cx, args, &format),
        ["debug", "clear"] => {
            if !args.flag("yes") {
                return CliOutcome::error(
                    "This permanently deletes every debug event. Run again with --yes to confirm.",
                );
            }
            match store::clear_debug_events(cx) {
                Ok(n) => CliOutcome::success(format!("Success: Deleted {n} debug events.\n")),
                Err(e) => CliOutcome::error(e),
            }
        }
        ["tasks", "list"] => tasks_list(cx, &format),
        ["tasks", "run"] => match tasks::run_due(cx, true) {
            Ok(results) => {
                let mut out = String::new();
                for (action, result) in &results {
                    match result {
                        Ok(m) => out.push_str(&format!("{}: {m}\n", tasks::action_label(action))),
                        Err(e) => out
                            .push_str(&format!("Warning: {}: {e}\n", tasks::action_label(action))),
                    }
                }
                out.push_str(&format!(
                    "Success: Ran {} scheduled action(s).\n",
                    results.len()
                ));
                CliOutcome::success(out)
            }
            Err(e) => CliOutcome::error(e),
        },
        [sub, ..] => CliOutcome::error(format!(
            "'{sub}' is not a registered subcommand of 'smtp'. See 'wp help smtp' for available subcommands."
        )),
    }
}

fn status<C: PluginHost>(cx: &mut C, format: &str) -> CliOutcome {
    let current = settings::load(cx);
    let mailer = current.mailer();
    let configured = mailer == "mail" || settings::mailer_configured(cx, &current, &mailer);
    let counts = reports::recent_counts(cx, 7);
    let backup = current.str("backup_connection", "mailer");
    let data = json!({
        "mailer": mailer,
        "mailer_title": mailer_title(&mailer),
        "configured": configured,
        "from_email": current.str("mail", "from_email"),
        "from_name": current.str("mail", "from_name"),
        "force_from_email": current.bool("mail", "from_email_force"),
        "force_from_name": current.bool("mail", "from_name_force"),
        "return_path": current.bool("mail", "return_path"),
        "do_not_send": current.bool("general", "do_not_send"),
        "logs_enabled": current.bool("logs", "enabled"),
        "backup_connection": backup,
        "smart_routing": current.bool("smart_routing", "enabled"),
        "constants": settings::constants_enabled(cx),
        "sent_7_days": counts.sent,
        "failed_7_days": counts.failed,
    });
    if format == "json" {
        return CliOutcome::success(format!("{data}\n"));
    }
    let yes = |b: bool| if b { "yes" } else { "no" }.to_owned();
    let rows = vec![
        vec!["Mailer".into(), mailer_title(&mailer)],
        vec!["Configured".into(), yes(configured)],
        vec!["From Email".into(), current.str("mail", "from_email")],
        vec!["From Name".into(), current.str("mail", "from_name")],
        vec![
            "Force From Email".into(),
            yes(current.bool("mail", "from_email_force")),
        ],
        vec![
            "Force From Name".into(),
            yes(current.bool("mail", "from_name_force")),
        ],
        vec![
            "Return Path".into(),
            yes(current.bool("mail", "return_path")),
        ],
        vec![
            "Do Not Send".into(),
            yes(current.bool("general", "do_not_send")),
        ],
        vec!["Email Log".into(), yes(current.bool("logs", "enabled"))],
        vec![
            "Backup Connection".into(),
            if backup.is_empty() {
                "none".into()
            } else {
                mailer_title(&backup)
            },
        ],
        vec![
            "Smart Routing".into(),
            yes(current.bool("smart_routing", "enabled")),
        ],
        vec![
            "WPMS_ON constants".into(),
            yes(settings::constants_enabled(cx)),
        ],
        vec!["Sent (7 days)".into(), counts.sent.to_string()],
        vec!["Failed (7 days)".into(), counts.failed.to_string()],
    ];
    CliOutcome::success(table(&["Field", "Value"], &rows))
}

fn test<C: PluginHost>(cx: &mut C, args: &CliArgs) -> CliOutcome {
    let to = args
        .get("to")
        .map(str::to_owned)
        .unwrap_or_else(|| cx.host_admin_email());
    let html = !args.flag("plain");
    let result = delivery::send_test_email(cx, &to, html);
    let diagnostics = result.diagnostics();
    if result.sent {
        let mut out = String::new();
        if !diagnostics.is_empty() {
            out.push_str(&diagnostics);
            out.push('\n');
        }
        out.push_str(&format!("Success: Test email sent to {to}.\n"));
        CliOutcome::success(out)
    } else {
        let mut stderr = String::new();
        if !diagnostics.is_empty() {
            stderr.push_str(&diagnostics);
            stderr.push('\n');
        }
        for hint in result.suggestions() {
            stderr.push_str(&format!("Hint: {hint}\n"));
        }
        let reason = result
            .report
            .as_ref()
            .and_then(|r| r.suppressed.clone())
            .unwrap_or_else(|| "The test email could not be sent.".into());
        stderr.push_str(&format!("Error: {reason}\n"));
        CliOutcome {
            exit_code: 1,
            stdout: String::new(),
            stderr,
        }
    }
}

fn logs_list<C: PluginHost>(cx: &mut C, args: &CliArgs, format: &str) -> CliOutcome {
    let status = match args.get("status") {
        None => None,
        Some("sent") => Some(store::STATUS_SENT),
        Some("failed") => Some(store::STATUS_FAILED),
        Some(other) => {
            return CliOutcome::error(format!("Invalid status '{other}'. Use sent or failed."));
        }
    };
    let limit: u64 = args
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20)
        .clamp(1, 500);
    let filter = LogFilter {
        search: args.get("search").unwrap_or_default().to_owned(),
        status,
        mailer: args.get("mailer").map(str::to_owned),
        page: 1,
        per_page: limit,
        ..Default::default()
    };
    let (items, _) = match store::list_logs(cx, &filter) {
        Ok(v) => v,
        Err(e) => return CliOutcome::error(e),
    };
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|e| {
            vec![
                e.id.to_string(),
                e.date_sent.clone(),
                store::status_label(e.status).to_owned(),
                e.mailer.clone(),
                one_line(&e.people.to.join(", "), 40),
                one_line(&e.subject, 60),
            ]
        })
        .collect();
    format_rows(
        format,
        &["id", "date_sent", "status", "mailer", "to", "subject"],
        &rows,
        Json::Array(items.iter().map(store::LogEntry::to_json).collect()),
    )
}

fn logs_get<C: PluginHost>(cx: &mut C, id: &str, format: &str) -> CliOutcome {
    let Ok(id) = id.parse::<i64>() else {
        return CliOutcome::error(format!("Invalid email log ID '{id}'."));
    };
    match store::get_log(cx, id) {
        Ok(Some(entry)) => {
            if format == "json" {
                return CliOutcome::success(format!("{}\n", entry.to_json()));
            }
            let rows = vec![
                vec!["id".into(), entry.id.to_string()],
                vec!["date_sent".into(), entry.date_sent.clone()],
                vec!["status".into(), store::status_label(entry.status).into()],
                vec!["mailer".into(), mailer_title(&entry.mailer)],
                vec!["subject".into(), one_line(&entry.subject, 80)],
                vec!["from".into(), entry.people.from.clone()],
                vec!["to".into(), entry.people.to.join(", ")],
                vec!["cc".into(), entry.people.cc.join(", ")],
                vec!["bcc".into(), entry.people.bcc.join(", ")],
                vec!["message_id".into(), entry.message_id.clone()],
                vec!["initiator".into(), entry.initiator_name.clone()],
                vec!["error".into(), one_line(&entry.error_text, 80)],
            ];
            CliOutcome::success(table(&["Field", "Value"], &rows))
        }
        Ok(None) => CliOutcome::error(format!("Could not find the email log entry with ID {id}.")),
        Err(e) => CliOutcome::error(e),
    }
}

fn logs_resend<C: PluginHost>(cx: &mut C, id: &str, args: &CliArgs) -> CliOutcome {
    let Ok(id) = id.parse::<i64>() else {
        return CliOutcome::error(format!("Invalid email log ID '{id}'."));
    };
    let to = args.get("to").map(|v| {
        v.split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    });
    match delivery::resend(cx, id, to) {
        Ok(report) if report.sent => CliOutcome::success(format!(
            "Success: Email #{id} was resent with {}.\n",
            mailer_title(&report.mailer_used())
        )),
        Ok(report) => CliOutcome::error(format!("Resend failed: {}", report.error())),
        Err(e) => CliOutcome::error(e),
    }
}

fn debug_list<C: PluginHost>(cx: &mut C, args: &CliArgs, format: &str) -> CliOutcome {
    let kind = match args.get("type") {
        None => None,
        Some("error") => Some(store::EVENT_ERROR),
        Some("debug") => Some(store::EVENT_DEBUG),
        Some(other) => {
            return CliOutcome::error(format!("Invalid type '{other}'. Use error or debug."));
        }
    };
    let limit: u64 = args
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20)
        .clamp(1, 500);
    let (items, _) = match store::list_debug_events(cx, kind, "", 1, limit) {
        Ok(v) => v,
        Err(e) => return CliOutcome::error(e),
    };
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|e| {
            vec![
                e.id.to_string(),
                e.created_at.clone(),
                e.type_label().to_owned(),
                one_line(&e.initiator, 30),
                one_line(&e.content, 80),
            ]
        })
        .collect();
    format_rows(
        format,
        &["id", "created_at", "type", "initiator", "content"],
        &rows,
        Json::Array(items.iter().map(store::DebugEvent::to_json).collect()),
    )
}

fn tasks_list<C: PluginHost>(cx: &mut C, format: &str) -> CliOutcome {
    if let Err(e) = tasks::ensure_scheduled(cx) {
        return CliOutcome::error(e);
    }
    let items = match store::list_tasks(cx) {
        Ok(v) => v,
        Err(e) => return CliOutcome::error(e),
    };
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|t| {
            vec![
                t.id.to_string(),
                t.action.clone(),
                t.data.status.clone(),
                t.date.clone(),
                t.data.last_run.clone(),
            ]
        })
        .collect();
    format_rows(
        format,
        &["id", "hook", "status", "scheduled", "last_run"],
        &rows,
        Json::Array(items.iter().map(store::Task::to_json).collect()),
    )
}
