//! Root entry points `/wp-signup.php` and `/wp-activate.php`, matching
//! WordPress 7.2 behavior on single-site and multisite installations.

use crate::admin::multisite_ops::{self, CreateSiteArgs};
use crate::{Ctx, login};
use wprs_db::esc_sql;
use wprs_feeds::Response;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::QueryContext as _;

fn nocache_headers() -> Vec<(String, String)> {
    vec![
        ("Content-Type".into(), "text/html; charset=UTF-8".into()),
        ("X-Robots-Tag".into(), "noindex, nofollow".into()),
        ("Expires".into(), "Wed, 11 Jan 1984 05:00:00 GMT".into()),
        (
            "Cache-Control".into(),
            "no-cache, must-revalidate, max-age=0, no-store, private".into(),
        ),
    ]
}

fn param(arr: &PhpArray, name: &str) -> String {
    match arr.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => String::from_utf8_lossy(s).into_owned(),
        Some(Value::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn col_str(row: &wprs_query::Row, name: &str) -> String {
    row.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_deref())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default()
}

fn col_i64(row: &wprs_query::Row, name: &str) -> i64 {
    col_str(row, name).trim().parse::<i64>().unwrap_or(0)
}

fn sql_quote(s: &str) -> String {
    let escaped = String::from_utf8_lossy(&esc_sql(s.as_bytes())).into_owned();
    format!("'{escaped}'")
}

fn registration_url(ctx: &mut Ctx) -> Result<Vec<u8>, String> {
    login::site_url(ctx, "wp-login.php?action=register", Some("login"))
}

fn site_opt_str(ctx: &mut Ctx, key: &str, default: &str) -> String {
    match wprs_options::site::get(ctx, key, Value::String(default.as_bytes().to_vec())) {
        Ok(Value::String(s)) => String::from_utf8_lossy(&s).into_owned(),
        _ => default.to_string(),
    }
}

fn render_signup_shell(
    ctx: &mut Ctx,
    title: &str,
    content: &str,
    status: u16,
) -> Result<Response, String> {
    let net_name = site_opt_str(ctx, "site_name", "WPRS");
    let net_name_esc =
        String::from_utf8_lossy(&login::esc_html(ctx, net_name.as_bytes())?).into_owned();
    let title_esc = String::from_utf8_lossy(&login::esc_html(ctx, title.as_bytes())?).into_owned();
    let home_url = multisite_ops::network_home_url(ctx, "");
    let home_url_esc =
        String::from_utf8_lossy(&login::esc_html(ctx, home_url.as_bytes())?).into_owned();
    let body = format!(
        "<!DOCTYPE html>\n\
         <html lang=\"en-US\">\n\
         <head>\n\
         <meta charset=\"UTF-8\" />\n\
         <meta name=\"robots\" content=\"noindex, nofollow\" />\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n\
         <title>{title_esc} &#8212; {net_name_esc}</title>\n\
         <style type=\"text/css\">\n\
           body {{ font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif; margin: 2em auto; max-width: 640px; padding: 0 1em; }}\n\
           .mu_register, .wp-activate-container {{ width: 90%; margin: 0 auto; }}\n\
           .error {{ background: #ffebe8; border: 1px solid #c00; padding: 8px 12px; margin: 12px 0; }}\n\
           label {{ display: block; font-weight: 600; margin-top: 10px; }}\n\
           input[type=text], input[type=email] {{ width: 100%; padding: 6px; box-sizing: border-box; }}\n\
           .submit {{ margin-top: 16px; }}\n\
         </style>\n\
         </head>\n\
         <body>\n\
         <div id=\"signup-content\" class=\"widecolumn\">\n\
           <p><a href=\"{home_url_esc}\">&larr; Back to {net_name_esc}</a></p>\n\
           {content}\n\
         </div>\n\
         </body>\n\
         </html>\n"
    );
    Ok(Response {
        status,
        headers: nocache_headers(),
        body: body.into_bytes(),
    })
}

/// `/wp-signup.php`.
pub(crate) fn serve_signup(ctx: &mut Ctx, query: &str) -> Result<Option<Response>, String> {
    if !ctx.is_multisite {
        let loc = registration_url(ctx)?;
        return login::redirect(ctx, nocache_headers(), loc, 302).map(Some);
    }
    if ctx.blog_id != 1 {
        let loc = multisite_ops::network_site_url(ctx, "wp-signup.php").into_bytes();
        return login::redirect(ctx, nocache_headers(), loc, 302).map(Some);
    }

    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let new_slug = param(&get, "new");
    if !new_slug.is_empty()
        && let Ok(Value::Array(illegal)) =
            wprs_options::site::get(ctx, "illegal_names", Value::Array(PhpArray::new()))
        && illegal
            .iter()
            .any(|(_, v)| String::from_utf8_lossy(&v.to_string_bytes()) == new_slug)
    {
        let loc = multisite_ops::network_home_url(ctx, "").into_bytes();
        return login::redirect(ctx, nocache_headers(), loc, 302).map(Some);
    }

    let active_signup = site_opt_str(ctx, "registration", "none");
    if !matches!(active_signup.as_str(), "all" | "user" | "blog") {
        let html = "<div class=\"mu_register wp-signup-container\">\
                    <h2>Registration has been disabled.</h2>\
                    <p>Site and user registration is currently disabled on this network.</p>\
                    </div>";
        return render_signup_shell(ctx, "Registration Disabled", html, 200).map(Some);
    }
    if active_signup == "blog" && ctx.current_user == 0 {
        let html = "<div class=\"mu_register wp-signup-container\">\
                    <h2>Login Required</h2>\
                    <p>You must first log in, and then you can create a new site.</p>\
                    </div>";
        return render_signup_shell(ctx, "Login Required", html, 403).map(Some);
    }

    let is_illegal_name = |ctx: &mut Ctx, candidate: &str| -> bool {
        const RESERVED: &[&str] = &[
            "www",
            "web",
            "root",
            "admin",
            "main",
            "invite",
            "administrator",
            "files",
            "blog",
        ];
        if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(candidate)) {
            return true;
        }
        if let Ok(Value::Array(illegal)) =
            wprs_options::site::get(ctx, "illegal_names", Value::Array(PhpArray::new()))
            && illegal.iter().any(|(_, v)| {
                String::from_utf8_lossy(&v.to_string_bytes()).eq_ignore_ascii_case(candidate)
            })
        {
            return true;
        }
        false
    };

    let mut error_msg = String::new();
    let mut confirmation_html = String::new();
    if ctx.method == "POST" {
        let post = wprs_php::functions::parse_str_arrays(&ctx.rest_body.0);
        let user_name = param(&post, "user_name").trim().to_string();
        let user_email = param(&post, "user_email").trim().to_string();
        let signup_for = if active_signup == "user" {
            "user".to_string()
        } else {
            let v = param(&post, "signup_for");
            if v == "user" && active_signup == "all" {
                "user".to_string()
            } else {
                "blog".to_string()
            }
        };
        let blogname = multisite_ops::sanitize_site_slug(&param(&post, "blogname"));
        let blog_title = param(&post, "blog_title").trim().to_string();

        if user_name.len() < 4
            || !user_name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            error_msg = "Usernames can only contain lowercase letters (a-z) and numbers, and must be at least 4 characters.".to_string();
        } else if is_illegal_name(ctx, &user_name) {
            error_msg = "That username is not allowed.".to_string();
        } else if !wprs_formatting::email::is_email(ctx, user_email.as_bytes()).to_bool() {
            error_msg = "Please enter a valid email address.".to_string();
        } else if wprs_model::user::username_exists(ctx, user_name.as_bytes())
            .map_err(|e| e.to_string())?
            .is_some()
        {
            error_msg = "Sorry, that username already exists!".to_string();
        } else if wprs_model::user::email_exists(ctx, user_email.as_bytes())
            .map_err(|e| e.to_string())?
            .is_some()
        {
            error_msg = "Sorry, that email address is already used!".to_string();
        } else if signup_for == "blog" && (blogname.len() < 4 || blog_title.is_empty()) {
            error_msg =
                "Please provide a valid site address (at least 4 characters) and site title."
                    .to_string();
        } else if signup_for == "blog" && is_illegal_name(ctx, &blogname) {
            error_msg = "That site name is not allowed.".to_string();
        } else {
            let net_domain = multisite_ops::current_network_domain(ctx);
            let net_path = multisite_ops::current_network_path(ctx);
            let (domain, path, title) = if signup_for == "blog" && active_signup != "user" {
                let (d, p) = if ctx.subdomain_install {
                    (format!("{blogname}.{net_domain}"), "/".to_string())
                } else {
                    (
                        net_domain,
                        format!("{}{blogname}/", net_path.trim_end_matches('/')),
                    )
                };
                (d, p, blog_title)
            } else {
                (String::new(), String::new(), String::new())
            };
            let base = ctx.base_prefix();
            let site_taken = if !domain.is_empty() && !path.is_empty() {
                let existing = ctx
                    .query_rows(&format!(
                        "SELECT blog_id FROM `{base}blogs` WHERE domain = {} AND path = {} LIMIT 1",
                        sql_quote(&domain),
                        sql_quote(&path),
                    ))
                    .map_err(|e| e.to_string())?;
                !existing.is_empty()
            } else {
                false
            };
            if site_taken {
                error_msg = "Sorry, that site already exists!".to_string();
            } else {
                let key = wprs_auth::pluggable::generate_password(32).map_err(|e| e.to_string())?;
                ctx.query_execute(&format!(
                    "INSERT INTO `{base}signups` \
                     (domain, path, title, user_login, user_email, registered, activated, active, activation_key, meta) \
                     VALUES ({}, {}, {}, {}, {}, NOW(), '0000-00-00 00:00:00', 0, {}, '{{}}')",
                    sql_quote(&domain),
                    sql_quote(&path),
                    sql_quote(&title),
                    sql_quote(&user_name),
                    sql_quote(&user_email),
                    sql_quote(&key),
                ))
                .map_err(|e| e.to_string())?;
                let activate_url =
                    multisite_ops::network_site_url(ctx, &format!("wp-activate.php?key={key}"));
                let site_name =
                    String::from_utf8_lossy(&crate::option_text(ctx, "blogname")).into_owned();
                let site_label = if site_name.is_empty() {
                    "WordPress"
                } else {
                    site_name.as_str()
                };
                let mail_subject = format!("[{site_label}] Activate {user_name}");
                let mail_body = format!(
                    "To activate your user, please click the following link:\n\n{activate_url}\n\nAfter you activate, you will receive another email with your login.\n"
                );
                let _ = wprs_mail::wp_mail(
                    ctx,
                    Value::String(user_email.as_bytes().to_vec()),
                    Value::String(mail_subject.into_bytes()),
                    Value::String(mail_body.into_bytes()),
                    Value::String(Vec::new()),
                    Value::Array(PhpArray::new()),
                );
                let user_esc =
                    String::from_utf8_lossy(&login::esc_html(ctx, user_name.as_bytes())?)
                        .into_owned();
                let email_esc =
                    String::from_utf8_lossy(&login::esc_html(ctx, user_email.as_bytes())?)
                        .into_owned();
                confirmation_html = format!(
                    "<div class=\"mu_register wp-signup-container\">\
                     <h2>{user_esc} is your new username</h2>\
                     <p>Before you can start using your new username, you must activate it.</p>\
                     <p>Check your inbox at <strong>{email_esc}</strong> and click the link given.</p>\
                     </div>"
                );
            }
        }
    }

    if !confirmation_html.is_empty() {
        return render_signup_shell(ctx, "Signup Confirmation", &confirmation_html, 200).map(Some);
    }

    let err_html = if error_msg.is_empty() {
        String::new()
    } else {
        let e = String::from_utf8_lossy(&login::esc_html(ctx, error_msg.as_bytes())?).into_owned();
        format!("<p class=\"error\">{e}</p>")
    };
    let blog_fields = if active_signup == "all" || active_signup == "blog" {
        "<p><label for=\"blogname\">Site Name:</label>\
         <input type=\"text\" name=\"blogname\" id=\"blogname\" /></p>\
         <p><label for=\"blog_title\">Site Title:</label>\
         <input type=\"text\" name=\"blog_title\" id=\"blog_title\" /></p>"
    } else {
        ""
    };
    let action_url = multisite_ops::network_site_url(ctx, "wp-signup.php");
    let action_url_esc =
        String::from_utf8_lossy(&login::esc_html(ctx, action_url.as_bytes())?).into_owned();
    let form_html = format!(
        "<div class=\"mu_register wp-signup-container\">\n\
         <h2>Get your own account</h2>\n\
         {err_html}\n\
         <form id=\"setupform\" method=\"post\" action=\"{action_url_esc}\">\n\
           <input type=\"hidden\" name=\"signup_for\" value=\"{}\" />\n\
           <p><label for=\"user_name\">Username:</label>\
              <input type=\"text\" name=\"user_name\" id=\"user_name\" required /></p>\n\
           <p><label for=\"user_email\">Email Address:</label>\
              <input type=\"email\" name=\"user_email\" id=\"user_email\" required /></p>\n\
           {blog_fields}\n\
           <p class=\"submit\"><input type=\"submit\" name=\"submit\" class=\"submit\" value=\"Signup\" /></p>\n\
         </form>\n\
         </div>",
        if active_signup == "user" {
            "user"
        } else {
            "blog"
        }
    );
    render_signup_shell(ctx, "Sign Up", &form_html, 200).map(Some)
}

/// `/wp-activate.php`.
pub(crate) fn serve_activate(ctx: &mut Ctx, query: &str) -> Result<Option<Response>, String> {
    if !ctx.is_multisite {
        let loc = registration_url(ctx)?;
        return login::redirect(ctx, nocache_headers(), loc, 302).map(Some);
    }

    let get = wprs_php::functions::parse_str_arrays(query.as_bytes());
    let post = if ctx.method == "POST" {
        wprs_php::functions::parse_str_arrays(&ctx.rest_body.0)
    } else {
        PhpArray::new()
    };
    let gkey = param(&get, "key");
    let pkey = param(&post, "key");
    if !gkey.is_empty() && !pkey.is_empty() && gkey != pkey {
        let html = "<div class=\"wp-activate-container\"><h2>An error occurred during the activation</h2>\
                    <p>A key value mismatch has been detected. Please follow the link provided in your activation email.</p></div>";
        return render_signup_shell(ctx, "Activation Error", html, 400).map(Some);
    }
    let key = if !gkey.is_empty() { gkey } else { pkey };
    if key.is_empty() {
        let action_url = multisite_ops::network_site_url(ctx, "wp-activate.php");
        let action_url_esc =
            String::from_utf8_lossy(&login::esc_html(ctx, action_url.as_bytes())?).into_owned();
        let html = format!(
            "<div class=\"wp-activate-container\">\n\
             <h2>Activation Key Required</h2>\n\
             <form name=\"activateform\" id=\"activateform\" method=\"post\" action=\"{action_url_esc}\">\n\
               <p><label for=\"key\">Activation Key:</label>\
                  <input type=\"text\" name=\"key\" id=\"key\" value=\"\" size=\"50\" /></p>\n\
               <p class=\"submit\"><input id=\"submit\" type=\"submit\" name=\"Submit\" class=\"submit\" value=\"Activate\" /></p>\n\
             </form>\n\
             </div>"
        );
        return render_signup_shell(ctx, "Activate", &html, 404).map(Some);
    }

    let base = ctx.base_prefix();
    let rows = ctx
        .query_rows(&format!(
            "SELECT * FROM `{base}signups` WHERE activation_key = {} LIMIT 1",
            sql_quote(&key)
        ))
        .map_err(|e| e.to_string())?;
    let Some(signup) = rows.first() else {
        let html = "<div class=\"wp-activate-container\"><h2>An error occurred during the activation</h2>\
                    <p>Invalid activation key.</p></div>";
        return render_signup_shell(ctx, "Activation Error", html, 404).map(Some);
    };

    let active = col_i64(signup, "active") != 0;
    let user_login = col_str(signup, "user_login");
    let user_email = col_str(signup, "user_email");
    let domain = col_str(signup, "domain");
    let path = col_str(signup, "path");
    let title = col_str(signup, "title");

    if active {
        let html = "<div class=\"wp-activate-container\"><h2>Your account is already active.</h2>\
                    <p>This signup has already been activated.</p></div>";
        return render_signup_shell(ctx, "Already Active", html, 200).map(Some);
    }

    // Atomically claim this activation key before creating the user/site so
    // concurrent requests cannot double-activate the same signup.
    let claimed = ctx
        .query_execute(&format!(
            "UPDATE `{base}signups` SET active = 1, activated = NOW() WHERE activation_key = {} AND active = 0",
            sql_quote(&key)
        ))
        .map_err(|e| e.to_string())?;
    if claimed == 0 {
        let html = "<div class=\"wp-activate-container\"><h2>Your account is already active.</h2>\
                    <p>This signup has already been activated.</p></div>";
        return render_signup_shell(ctx, "Already Active", html, 200).map(Some);
    }

    let (uid, password) = multisite_ops::create_network_user(ctx, &user_login, &user_email, None)?;
    let mut site_msg = String::new();
    if !domain.is_empty() && !path.is_empty() {
        let scheme = multisite_ops::network_scheme(ctx);
        let blog_id = multisite_ops::create_site(
            ctx,
            &CreateSiteArgs {
                domain: domain.clone(),
                path: path.clone(),
                title: if title.is_empty() {
                    user_login.clone()
                } else {
                    title
                },
                user_id: uid,
                network_id: ctx.network_id.max(1),
                public: true,
                scheme: scheme.clone(),
                default_theme: "twentytwentyfive".to_string(),
                admin_email: user_email.clone(),
            },
        )?;
        let site_url = format!("{scheme}://{domain}{path}");
        let site_url_esc =
            String::from_utf8_lossy(&login::esc_html(ctx, site_url.as_bytes())?).into_owned();
        site_msg = format!(
            "<p>Your site (#{blog_id}) is now active at <a href=\"{site_url_esc}\">{site_url_esc}</a>.</p>"
        );
    }

    let login_esc =
        String::from_utf8_lossy(&login::esc_html(ctx, user_login.as_bytes())?).into_owned();
    let pass_esc =
        String::from_utf8_lossy(&login::esc_html(ctx, password.as_bytes())?).into_owned();
    let html = format!(
        "<div class=\"wp-activate-container\">\n\
         <h2>Your account is now active!</h2>\n\
         <p>Username: <strong>{login_esc}</strong></p>\n\
         <p>Password: <code>{pass_esc}</code></p>\n\
         {site_msg}\n\
         </div>"
    );
    render_signup_shell(ctx, "Account Active", &html, 200).map(Some)
}
