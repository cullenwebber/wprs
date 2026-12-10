//! wprs's own updates on the Updates screen (ADR 0020): the offer from the
//! signed feed in core_upgrade_preamble()/list_core_update() markup, the
//! automatic-updates line, "Update now" (do-core-upgrade) with a progress
//! page, update_nag(), the Dashboard > Updates count and the outcome notice.
//!
//! All of it applies only while the updater is active
//! (`crate::updater::runtime()`); otherwise the screens render as the
//! WordPress port does with wordpress.org out of reach.

use super::options::Request;
use super::page::{self, Admin, esc_attr, esc_url};
use super::{Result, unsupported};
use crate::Ctx;
use crate::updater::{self, Offer};
use wprs_feeds::Response;
use wprs_php::{Key, Value};
use wprs_update::policy::AutoMode;
use wprs_update::settings::ManagedReason;
use wprs_update::status::State;

pub fn active() -> bool {
    updater::runtime().is_some()
}

pub fn current_version() -> &'static str {
    wprs_update::VERSION
}

fn esc_html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#039;")
}

/// The automatic-update policy in force: `[updates] auto`, refined by the
/// Updates screen's toggle (the `auto_update_core_major` site option) as
/// WordPress's core_auto_updates_settings() does.
pub fn effective_auto(ctx: &mut Ctx) -> AutoMode {
    let Some(rt) = updater::runtime() else {
        return AutoMode::Off;
    };
    if rt.config.auto == AutoMode::Off {
        return AutoMode::Off;
    }
    match wprs_options::site::get(ctx, "auto_update_core_major", Value::Bool(false)) {
        Ok(Value::String(v)) if v == b"enabled" => AutoMode::All,
        Ok(Value::String(v)) if v == b"disabled" => AutoMode::Minor,
        _ => rt.config.auto,
    }
}

/// "Last checked": the wprs check's time when there is one.
pub fn last_checked(ctx: &mut Ctx) -> Option<i64> {
    updater::checked(ctx).map(|c| c.last_checked)
}

/// "Check again" (force-check=1), and the first visit with no stored check.
pub fn maybe_check(ctx: &mut Ctx, force: bool) {
    if active() && (force || updater::checked(ctx).is_none()) {
        updater::check_now(ctx);
    }
}

/// core_auto_updates_settings()'s status paragraph.
pub fn auto_update_status(ctx: &mut Ctx, base: &str) -> Result<String> {
    let mode = effective_auto(ctx);
    let configured_off = updater::runtime().is_some_and(|rt| rt.config.auto == AutoMode::Off);
    let managed = updater::runtime().is_some_and(|rt| rt.managed.is_some());
    let action = format!("{base}?action=core-major-auto-updates-settings");
    let toggle = |ctx: &mut Ctx, value: &str, class: &str, text: &str| -> Result<String> {
        let token = page::nonce(ctx, "core-major-auto-updates-nonce")?;
        let url = esc_url(
            ctx,
            format!("{action}&value={value}&_wpnonce={token}").as_bytes(),
        )?;
        Ok(format!(
            "<br /><a href=\"{url}\" class=\"core-auto-update-settings-link core-auto-update-settings-link-{class}\">{text}</a>"
        ))
    };
    let mut out = String::from("\n\t<p class=\"auto-update-status\">\n\t\t");
    if managed || mode == AutoMode::Off {
        out.push_str("This site will not receive automatic updates for new versions of WPRS.");
    } else if mode == AutoMode::All {
        out.push_str("This site is automatically kept up to date with each new version of WPRS.");
        if !configured_off {
            out.push_str(&toggle(
                ctx,
                "disable",
                "disable",
                "Switch to automatic updates for maintenance and security releases only.",
            )?);
        }
    } else {
        out.push_str(
            "This site is automatically kept up to date with maintenance and security releases of WPRS only.",
        );
        out.push_str(&toggle(
            ctx,
            "enable",
            "enable",
            "Enable automatic updates for all new versions of WPRS.",
        )?);
    }
    out.push_str("\t</p>\n\n\t");
    Ok(out)
}

fn managed_message(reason: &ManagedReason) -> String {
    let how = match reason {
        ManagedReason::Container => {
            "Pull the new image (for example <code>docker pull ghcr.io/cullenwebber/wprs:latest</code>) and recreate the container, or set <code>WPRS_UPDATE_DEPLOY_HOOK</code> (Vercel Deploy Hook or GitHub Actions dispatch URL) to enable 1-click updates right here."
        }
        ManagedReason::ReadOnlyBinary | ManagedReason::ReadOnlyRoot => {
            "Run <code>sudo wprs update install</code> on the server, or set <code>WPRS_UPDATE_DEPLOY_HOOK</code> to trigger a managed deploy."
        }
        ManagedReason::NotReleaseBuild => {
            "Rebuild your WPRS binary from the new release sources (<code>wprs build --restart</code>)."
        }
        ManagedReason::Configured => {
            "Update the image or package that installed WPRS, or set <code>WPRS_UPDATE_DEPLOY_HOOK</code> to enable 1-click updates."
        }
    };
    format!(
        "Updates for this site come from where WPRS was installed: {}. {how}",
        esc_html_text(reason.describe())
    )
}

const UPDATER_UI_CSS: &str = r#"<style>
.wprs-upgrade-actions {
	display: flex;
	align-items: center;
	flex-wrap: wrap;
	gap: 10px;
}
.wprs-upgrade-submitting-label {
	color: #50575e;
	font-size: 13px;
}
.wprs-inline-spinner {
	display: none;
	width: 18px;
	height: 18px;
	border: 2px solid #dcdcde;
	border-top-color: var(--wp-admin-theme-color, #3858e9);
	border-radius: 50%;
	box-sizing: border-box;
	animation: wprs-spin 0.75s linear infinite;
}
.wprs-inline-spinner.is-active {
	display: inline-block;
}
.wprs-upgrader-card {
	background: #fff;
	border: 1px solid #c3c4c7;
	box-shadow: 0 1px 1px rgba(0, 0, 0, 0.04);
	max-width: 680px;
	margin-top: 16px;
	border-radius: 2px;
	overflow: hidden;
}
.wprs-upgrader-head {
	display: flex;
	align-items: center;
	gap: 14px;
	padding: 18px 20px 16px;
}
.wprs-upgrader-icon {
	flex: 0 0 32px;
	width: 32px;
	height: 32px;
	border-radius: 50%;
	display: inline-flex;
	align-items: center;
	justify-content: center;
	background: color-mix(in srgb, var(--wp-admin-theme-color, #3858e9) 12%, #fff);
	color: var(--wp-admin-theme-color, #3858e9);
}
.wprs-upgrader-card[data-state="done"] .wprs-upgrader-icon {
	background: #edfaef;
	color: #00a32a;
}
.wprs-upgrader-card[data-state="error"] .wprs-upgrader-icon {
	background: #fcf0f1;
	color: #d63638;
}
.wprs-upgrader-icon .dashicons {
	font-size: 20px;
	width: 20px;
	height: 20px;
	line-height: 20px;
}
.wprs-loader {
	display: inline-block;
	width: 18px;
	height: 18px;
	border: 2.5px solid color-mix(in srgb, var(--wp-admin-theme-color, #3858e9) 25%, #fff);
	border-top-color: var(--wp-admin-theme-color, #3858e9);
	border-radius: 50%;
	box-sizing: border-box;
	animation: wprs-spin 0.75s linear infinite;
}
.wprs-loader-sm {
	width: 14px;
	height: 14px;
	border-width: 2px;
}
@keyframes wprs-spin {
	to { transform: rotate(360deg); }
}
.wprs-upgrader-title-group {
	flex: 1 1 auto;
	min-width: 0;
}
.wprs-upgrader-heading,
.update-core-php .wprs-upgrader-heading {
	margin: 0 !important;
	padding: 0 !important;
	font-size: 16px;
	font-weight: 600;
	line-height: 1.35;
	color: #1d2327;
}
.wprs-upgrader-subtitle,
.update-core-php .wprs-upgrader-subtitle {
	margin: 3px 0 0 !important;
	padding: 0 !important;
	font-size: 13px;
	color: #50575e;
	line-height: 1.45;
}
.wprs-upgrader-timer {
	flex: 0 0 auto;
	font-size: 12px;
	font-variant-numeric: tabular-nums;
	color: #646970;
	background: #f6f7f7;
	border: 1px solid #dcdcde;
	border-radius: 3px;
	padding: 2px 8px;
}
.wprs-progress-track {
	position: relative;
	height: 4px;
	background: #f0f0f1;
	overflow: hidden;
}
.wprs-progress-bar {
	position: relative;
	height: 4px;
	background: var(--wp-admin-theme-color, #3858e9);
	transition: width 0.5s ease, background-color 0.3s ease;
}
.wprs-progress-bar.is-indeterminate::after {
	content: "";
	position: absolute;
	inset: 0;
	background: linear-gradient(90deg, transparent, rgba(255, 255, 255, 0.45), transparent);
	animation: wprs-shimmer 1.5s ease-in-out infinite;
}
@keyframes wprs-shimmer {
	0% { transform: translateX(-100%); }
	100% { transform: translateX(100%); }
}
.wprs-upgrader-card[data-state="done"] .wprs-progress-bar {
	background: #00a32a;
}
.wprs-upgrader-card[data-state="error"] .wprs-progress-bar {
	background: #d63638;
}
.wprs-update-steps {
	padding: 16px 20px;
}
.wprs-step-list {
	list-style: none;
	margin: 0;
	padding: 0;
}
.wprs-step {
	display: flex;
	align-items: flex-start;
	gap: 10px;
	padding: 7px 0;
	font-size: 13px;
	line-height: 1.5;
	color: #1d2327;
}
.wprs-step.is-pending {
	color: #8c8f94;
}
.wprs-step.is-active {
	font-weight: 600;
	color: #1d2327;
}
.wprs-step.is-error {
	color: #b32d2e;
	font-weight: 600;
}
.wprs-step-badge {
	flex: 0 0 18px;
	width: 18px;
	height: 20px;
	display: inline-flex;
	align-items: center;
	justify-content: center;
}
.wprs-step.is-done .wprs-step-badge .dashicons {
	color: #00a32a;
	font-size: 18px;
	width: 18px;
	height: 18px;
	line-height: 18px;
}
.wprs-step.is-error .wprs-step-badge .dashicons {
	color: #d63638;
	font-size: 18px;
	width: 18px;
	height: 18px;
	line-height: 18px;
}
.wprs-step-dot {
	width: 7px;
	height: 7px;
	border-radius: 50%;
	background: #c3c4c7;
	display: inline-block;
}
.wprs-step-text {
	flex: 1 1 auto;
	min-width: 0;
	word-break: break-word;
}
.wprs-update-result {
	padding: 0 20px;
}
.wprs-update-result .notice {
	margin: 0 0 14px;
}
.wprs-upgrader-footer {
	display: flex;
	align-items: center;
	justify-content: space-between;
	flex-wrap: wrap;
	gap: 10px 16px;
	padding: 12px 20px;
	background: #f6f7f7;
	border-top: 1px solid #dcdcde;
	font-size: 13px;
}
.wprs-update-details summary {
	cursor: pointer;
	color: var(--wp-admin-theme-color, #3858e9);
	user-select: none;
}
.wprs-update-details summary:hover {
	color: var(--wp-admin-theme-color-darker-10, #2145e6);
}
.wprs-detail-line {
	margin: 8px 0 0;
	color: #50575e;
	font-size: 12px;
	line-height: 1.5;
}
.wprs-back-link {
	color: var(--wp-admin-theme-color, #3858e9);
	text-decoration: none;
}
.wprs-back-link:hover {
	color: var(--wp-admin-theme-color-darker-10, #2145e6);
	text-decoration: underline;
}
@media screen and (max-width: 782px) {
	.wprs-upgrader-card {
		max-width: 100%;
		margin-top: 12px;
	}
	.wprs-upgrader-head {
		padding: 16px;
		gap: 12px;
		align-items: flex-start;
	}
	.wprs-upgrader-heading {
		font-size: 15px;
	}
	.wprs-update-steps {
		padding: 14px 16px;
	}
	.wprs-step {
		font-size: 14px;
	}
	.wprs-update-result {
		padding: 0 16px;
	}
	.wprs-upgrader-footer {
		padding: 12px 16px;
	}
}
</style>"#;

/// core_upgrade_preamble() for wprs: the offer and its "Update" form.
pub fn preamble(ctx: &mut Ctx, base: &str) -> Result<String> {
    let rt = updater::runtime().ok_or("updater inactive")?;
    let checked = updater::checked(ctx).unwrap_or_default();
    let mut out = String::new();
    let current = wprs_update::VERSION;
    match &checked.offer {
        Some(offer) => {
            out.push_str(UPDATER_UI_CSS);
            out.push_str("<h2 class=\"response\">An updated version of WPRS is available.</h2>");
            if rt.managed.is_some() {
                out.push_str("<div class=\"notice notice-warning inline\"><p><strong>Important:</strong> Before updating, please make sure your database and files are backed up. For help with updates, visit the <a href=\"https://wprs.dev/\">Updating WPRS</a> documentation page.</p></div>");
            } else {
                out.push_str("<div class=\"notice notice-warning inline\"><p><strong>Important:</strong> WPRS backs up your database before updating and keeps the previous version, so <code>wprs update rollback</code> can restore it. For help with updates, visit the <a href=\"https://wprs.dev/\">Updating WPRS</a> documentation page.</p></div>");
            }
            out.push_str("<ul class=\"core-updates\"><li>");
            out.push_str(&list_update(ctx, base, offer, rt.managed.as_ref())?);
            out.push_str("</li></ul>");
            if rt.managed.is_none() || updater::has_deploy_hook() {
                out.push_str("<p>While your site is being updated, it will briefly be in maintenance mode. As soon as your updates are complete, your site will return to normal.</p>");
            }
        }
        None => {
            out.push_str("<h2 class=\"response\">You have the latest version of WPRS.</h2><ul class=\"core-updates\"></ul>");
            let about = crate::login::admin_url(ctx, "about.php", "admin")?;
            let about = esc_url(ctx, &about)?;
            out.push_str(&format!(
                "<p><a href=\"{about}\">Learn more about WPRS {current}</a>.</p>"
            ));
        }
    }
    if let Some(error) = &checked.error {
        out.push_str(&format!(
            "<div class=\"notice notice-error inline\"><p>The update check failed: {}</p></div>",
            esc_html_text(error)
        ));
    }
    Ok(out)
}

/// list_core_update() for one offer.
fn list_update(
    ctx: &mut Ctx,
    base: &str,
    offer: &Offer,
    managed: Option<&ManagedReason>,
) -> Result<String> {
    let notes = esc_url(ctx, offer.notes_url.as_bytes())?;
    let version = esc_html_text(&offer.version);
    let security = if offer.security {
        " This is a security release."
    } else {
        ""
    };
    let mut out = format!(
        "<p>You can update from WPRS {} to <a href=\"{notes}\">WPRS {version}</a> automatically:{security}</p>",
        wprs_update::VERSION
    );
    if let Some(reason) = managed
        && !updater::has_deploy_hook()
    {
        out.push_str(&format!("<p>{}</p>", managed_message(reason)));
        return Ok(out);
    }
    let action = esc_url(ctx, format!("{base}?action=do-core-upgrade").as_bytes())?;
    let nonce = super::profile::nonce_field(ctx, "upgrade-core", "_wpnonce")?;
    let value = esc_attr(ctx, offer.version.as_bytes())?;
    out.push_str(&format!(
        "<form method=\"post\" action=\"{action}\" name=\"upgrade\" class=\"upgrade wprs-upgrade-form\">{nonce}<p class=\"wprs-upgrade-actions\"><input name=\"version\" value=\"{value}\" type=\"hidden\" /><input name=\"locale\" value=\"en_US\" type=\"hidden\" /><input type=\"submit\" name=\"upgrade\" id=\"upgrade\" class=\"button button-primary regular\" value=\"Update to version {value}\" /><span class=\"wprs-inline-spinner\" id=\"wprs-upgrade-btn-spinner\" aria-hidden=\"true\"></span><span class=\"wprs-upgrade-submitting-label\" id=\"wprs-upgrade-btn-status\" aria-live=\"polite\"></span></p></form><script>(function(){{var f=document.querySelector('.wprs-upgrade-form');if(!f)return;f.addEventListener('submit',function(){{var b=document.getElementById('upgrade'),s=document.getElementById('wprs-upgrade-btn-spinner'),t=document.getElementById('wprs-upgrade-btn-status');if(b){{b.disabled=true;b.value='Updating\\u2026';}}if(s)s.classList.add('is-active');if(t)t.textContent='Starting update\\u2026';}});}})();</script>"
    ));
    Ok(out)
}

fn post_value(request: &Request, name: &str) -> Option<Vec<u8>> {
    match request.post.get(&Key::from_bytes(name.as_bytes().to_vec())) {
        Some(Value::String(s)) => Some(super::options::unslash(s)),
        _ => None,
    }
}

/// do-core-upgrade for a wprs offer: start the update process, then the
/// "Update WPRS" page that follows its progress. None when the request is
/// not for the offered wprs release (the WordPress path continues).
pub fn do_upgrade(ctx: &mut Ctx, request: &Request, base: &str) -> Result<Option<String>> {
    if !active() {
        return Ok(None);
    }
    let Some(offer) = updater::offer(ctx) else {
        return Ok(None);
    };
    let Some(requested) = post_value(request, "version") else {
        return Ok(None);
    };
    if requested != offer.version.as_bytes() {
        return unsupported("do-core-upgrade for a version the feed does not offer");
    }
    let rt = updater::runtime().ok_or("updater inactive")?;
    let mut out = String::from("\t<div class=\"wrap\">\n\t<h1>Update WPRS</h1>\n");
    if ctx
        .wp_constants
        .get("DISALLOW_FILE_MODS")
        .is_some_and(crate::config::Constant::to_bool)
    {
        out.push_str("<div class=\"notice notice-error\"><p>File modifications are disabled on this site (<code>DISALLOW_FILE_MODS</code>).</p></div></div>");
        return Ok(Some(out));
    }
    if let Some(reason) = &rt.managed {
        if !updater::has_deploy_hook() {
            out.push_str(&format!(
                "<div class=\"notice notice-error\"><p>{}</p></div></div>",
                managed_message(reason)
            ));
            return Ok(Some(out));
        }
        match updater::trigger_deploy_hook(ctx, &offer.version) {
            Ok(msg) => {
                let admin_base = if ctx.is_multisite && base == "update-core.php" {
                    "network/update-core.php"
                } else {
                    base
                };
                let done_raw =
                    crate::login::admin_url(ctx, &format!("{admin_base}?wprs-updated=1"), "admin")?;
                let done = lossy_json(&done_raw);
                let done_href = esc_url(ctx, &done_raw)?;
                let back_raw = crate::login::admin_url(ctx, admin_base, "admin")?;
                let back_href = esc_url(ctx, &back_raw)?;
                let target = serde_json::to_string(&offer.version).unwrap_or_default();
                let esc_msg = esc_html_text(&msg);
                let from_ver = esc_html_text(wprs_update::VERSION);
                let ver = esc_html_text(&offer.version);
                out.push_str(UPDATER_UI_CSS);
                out.push_str(&format!(
                    r#"<div class="wprs-upgrader-card" id="wprs-upgrader-card" data-state="running">
	<div class="wprs-upgrader-head">
		<span class="wprs-upgrader-icon" id="wprs-upgrader-icon" aria-hidden="true"><span class="wprs-loader"></span></span>
		<div class="wprs-upgrader-title-group">
			<h2 class="wprs-upgrader-heading" id="wprs-upgrader-heading">Updating to WPRS {ver}&#8230;</h2>
			<p class="wprs-upgrader-subtitle" id="wprs-upgrader-subtitle">Please do not close this page while the update completes.</p>
		</div>
		<span class="wprs-upgrader-timer" id="wprs-upgrader-timer" aria-live="off">0s</span>
	</div>
	<div class="wprs-progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="40" id="wprs-progress-track">
		<div class="wprs-progress-bar is-indeterminate" id="wprs-progress-bar" style="width: 40%;"></div>
	</div>
	<div id="wprs-update-progress" class="wprs-update-steps" aria-live="polite">
		<ul class="wprs-step-list" id="wprs-step-list">
			<li class="wprs-step is-done">
				<span class="wprs-step-badge" aria-hidden="true"><span class="dashicons dashicons-yes"></span></span>
				<span class="wprs-step-text">Preparing update from WPRS {from_ver} to WPRS {ver}&#8230;</span>
			</li>
			<li class="wprs-step is-done">
				<span class="wprs-step-badge" aria-hidden="true"><span class="dashicons dashicons-yes"></span></span>
				<span class="wprs-step-text">Starting WPRS {ver} update rollout&#8230;</span>
			</li>
			<li class="wprs-step is-active" id="wprs-step-rollout">
				<span class="wprs-step-badge" aria-hidden="true"><span class="wprs-loader wprs-loader-sm"></span></span>
				<span class="wprs-step-text">Installing WPRS {ver} and restarting server&#8230;</span>
			</li>
			<li class="wprs-step is-pending" id="wprs-step-verify">
				<span class="wprs-step-badge" aria-hidden="true"><span class="wprs-step-dot"></span></span>
				<span class="wprs-step-text">Verifying WPRS {ver} is online&#8230;</span>
			</li>
		</ul>
	</div>
	<div id="wprs-update-result" class="wprs-update-result"></div>
	<div class="wprs-upgrader-footer">
		<details class="wprs-update-details">
			<summary>More details</summary>
			<p class="wprs-detail-line">{esc_msg}</p>
		</details>
		<a class="wprs-back-link" id="wprs-back-link" href="{back_href}">Return to WPRS Updates</a>
	</div>
</div>
<noscript><p>The update is running in the background. Reload <a href="{done_href}">WPRS Updates</a> shortly to see the updated version.</p></noscript>
<script>
(function(){{
	var target = {target};
	var doneUrl = {done};
	var card = document.getElementById('wprs-upgrader-card');
	var icon = document.getElementById('wprs-upgrader-icon');
	var heading = document.getElementById('wprs-upgrader-heading');
	var subtitle = document.getElementById('wprs-upgrader-subtitle');
	var timerEl = document.getElementById('wprs-upgrader-timer');
	var bar = document.getElementById('wprs-progress-bar');
	var track = document.getElementById('wprs-progress-track');
	var rolloutStep = document.getElementById('wprs-step-rollout');
	var verifyStep = document.getElementById('wprs-step-verify');
	var resultEl = document.getElementById('wprs-update-result');
	var backLink = document.getElementById('wprs-back-link');
	var startedAt = Date.now();
	var finished = false;
	var verifyingShown = false;

	function setStepState(el, state) {{
		if (!el) return;
		el.className = 'wprs-step is-' + state;
		var badge = el.querySelector('.wprs-step-badge');
		if (!badge) return;
		if (state === 'done') {{
			badge.innerHTML = '<span class="dashicons dashicons-yes"></span>';
		}} else if (state === 'active') {{
			badge.innerHTML = '<span class="wprs-loader wprs-loader-sm"></span>';
		}} else if (state === 'error') {{
			badge.innerHTML = '<span class="dashicons dashicons-no-alt"></span>';
		}} else {{
			badge.innerHTML = '<span class="wprs-step-dot"></span>';
		}}
	}}

	function setProgress(pct, indeterminate) {{
		if (bar) {{
			bar.style.width = pct + '%';
			bar.classList.toggle('is-indeterminate', !!indeterminate);
		}}
		if (track) track.setAttribute('aria-valuenow', String(pct));
	}}

	var tickId = setInterval(function(){{
		if (finished) return;
		var secs = Math.max(0, Math.floor((Date.now() - startedAt) / 1000));
		if (timerEl) timerEl.textContent = secs + 's';
		if (secs >= 3 && !verifyingShown) {{
			verifyingShown = true;
			setStepState(rolloutStep, 'done');
			setStepState(verifyStep, 'active');
			setProgress(72, true);
		}} else if (verifyingShown && secs < 60) {{
			setProgress(Math.min(92, 72 + Math.floor((secs - 3) / 2)), true);
		}}
		if (secs === 60 && subtitle) {{
			subtitle.textContent = 'Still waiting for the new version to finish starting up\u2026 You can leave this page open.';
		}}
	}}, 1000);

	function finish() {{
		if (finished) return;
		finished = true;
		clearInterval(tickId);
		if (card) card.setAttribute('data-state', 'done');
		if (icon) icon.innerHTML = '<span class="dashicons dashicons-yes"></span>';
		if (heading) heading.textContent = 'WPRS updated to version ' + target;
		if (subtitle) subtitle.textContent = 'Your site is now running the latest version.';
		setStepState(rolloutStep, 'done');
		setStepState(verifyStep, 'done');
		setProgress(100, false);
		if (resultEl) {{
			resultEl.innerHTML = '<div class="notice notice-success inline"><p><strong>WPRS updated successfully.</strong> Returning to WPRS Updates\u2026</p></div>';
		}}
		if (backLink) {{
			backLink.href = doneUrl;
			backLink.textContent = 'Go to WPRS Updates';
		}}
		setTimeout(function(){{ window.location.href = doneUrl; }}, 900);
	}}

	function poll(){{
		if (finished) return;
		fetch('/__wprs/health', {{ cache: 'no-store' }}).then(function(r){{ return r.json(); }}).then(function(d){{
			if (d && d.version === target) {{ finish(); return; }}
			setTimeout(poll, 2000);
		}}).catch(function(){{ setTimeout(poll, 2000); }});
	}}
	setTimeout(poll, 1500);
}})();
</script>
</div>
"#
                ));
                return Ok(Some(out));
            }
            Err(error) => {
                out.push_str(&format!(
                    "<div class=\"notice notice-error\"><p>Deploy hook failed: {}</p></div></div>",
                    esc_html_text(&error)
                ));
                return Ok(Some(out));
            }
        }
    }
    let started = if updater::running() {
        Ok(0)
    } else {
        updater::spawn_install(&offer.version, "admin")
    };
    if let Err(error) = started {
        out.push_str(&format!(
            "<div class=\"notice notice-error\"><p>Installation failed. {}</p></div></div>",
            esc_html_text(&error)
        ));
        return Ok(Some(out));
    }
    let admin_base = if ctx.is_multisite && base == "update-core.php" {
        "network/update-core.php"
    } else {
        base
    };
    let status = crate::login::admin_url(
        ctx,
        &format!("{admin_base}?action=wprs-update-status"),
        "admin",
    )?;
    let status = lossy_json(&status);
    let done_raw = crate::login::admin_url(ctx, &format!("{admin_base}?wprs-updated=1"), "admin")?;
    let done = lossy_json(&done_raw);
    let back_raw = crate::login::admin_url(ctx, admin_base, "admin")?;
    let back_href = esc_url(ctx, &back_raw)?;
    let version = esc_html_text(&offer.version);
    let target = serde_json::to_string(&offer.version).unwrap_or_default();
    out.push_str(UPDATER_UI_CSS);
    out.push_str(&format!(
        r#"<div class="wprs-upgrader-card" id="wprs-upgrader-card" data-state="running">
	<div class="wprs-upgrader-head">
		<span class="wprs-upgrader-icon" id="wprs-upgrader-icon" aria-hidden="true"><span class="wprs-loader"></span></span>
		<div class="wprs-upgrader-title-group">
			<h2 class="wprs-upgrader-heading" id="wprs-upgrader-heading">Updating to WPRS {version}&#8230;</h2>
			<p class="wprs-upgrader-subtitle" id="wprs-upgrader-subtitle">Please do not close this page while the update completes.</p>
		</div>
		<span class="wprs-upgrader-timer" id="wprs-upgrader-timer" aria-live="off">0s</span>
	</div>
	<div class="wprs-progress-track" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="20" id="wprs-progress-track">
		<div class="wprs-progress-bar is-indeterminate" id="wprs-progress-bar" style="width: 20%;"></div>
	</div>
	<div id="wprs-update-progress" class="wprs-update-steps" aria-live="polite">
		<ul class="wprs-step-list">
			<li class="wprs-step is-active">
				<span class="wprs-step-badge" aria-hidden="true"><span class="wprs-loader wprs-loader-sm"></span></span>
				<span class="wprs-step-text">Starting the update to WPRS {version}&#8230;</span>
			</li>
		</ul>
	</div>
	<div id="wprs-update-result" class="wprs-update-result"></div>
	<div class="wprs-upgrader-footer">
		<span></span>
		<a class="wprs-back-link" id="wprs-back-link" href="{back_href}">Return to WPRS Updates</a>
	</div>
</div>
<noscript><p>The update runs in the background. Reload <a href="{back_href}">Updates</a> in a minute to see the result.</p></noscript>
<script>
(function () {{
	var card = document.getElementById( 'wprs-upgrader-card' );
	var icon = document.getElementById( 'wprs-upgrader-icon' );
	var heading = document.getElementById( 'wprs-upgrader-heading' );
	var subtitle = document.getElementById( 'wprs-upgrader-subtitle' );
	var timerEl = document.getElementById( 'wprs-upgrader-timer' );
	var bar = document.getElementById( 'wprs-progress-bar' );
	var track = document.getElementById( 'wprs-progress-track' );
	var box = document.getElementById( 'wprs-update-progress' );
	var result = document.getElementById( 'wprs-update-result' );
	var backLink = document.getElementById( 'wprs-back-link' );
	var statusUrl = {status};
	var doneUrl = {done};
	var target = {target};
	var startedAt = Date.now();
	var finished = false;
	function esc( s ) {{ var d = document.createElement( 'div' ); d.textContent = s; return d.innerHTML; }}
	function setProgress( pct, indeterminate ) {{
		if ( bar ) {{
			bar.style.width = pct + '%';
			bar.classList.toggle( 'is-indeterminate', !! indeterminate );
		}}
		if ( track ) track.setAttribute( 'aria-valuenow', String( pct ) );
	}}
	var tickId = setInterval( function () {{
		if ( finished ) return;
		var secs = Math.max( 0, Math.floor( ( Date.now() - startedAt ) / 1000 ) );
		if ( timerEl ) timerEl.textContent = secs + 's';
	}}, 1000 );
	function renderSteps( lines, isDone, isError ) {{
		if ( ! box || ! lines || ! lines.length ) return;
		var items = lines.map( function ( l, idx ) {{
			var isLast = idx === lines.length - 1;
			var cls = 'is-done';
			var badge = '<span class="dashicons dashicons-yes"></span>';
			if ( isLast && isError ) {{
				cls = 'is-error';
				badge = '<span class="dashicons dashicons-no-alt"></span>';
			}} else if ( isLast && ! isDone ) {{
				cls = 'is-active';
				badge = '<span class="wprs-loader wprs-loader-sm"></span>';
			}}
			return '<li class="wprs-step ' + cls + '"><span class="wprs-step-badge" aria-hidden="true">' + badge + '</span><span class="wprs-step-text">' + esc( l ) + '</span></li>';
		}} ).join( '' );
		box.innerHTML = '<ul class="wprs-step-list">' + items + '</ul>';
	}}
	function poll() {{
		if ( finished ) return;
		fetch( statusUrl, {{ credentials: 'same-origin', cache: 'no-store' }} ).then( function ( r ) {{ return r.json(); }} ).then( function ( d ) {{
			var s = d.status;
			if ( s && s.to === target ) {{
				var settled = s.state !== 'running' && ! d.running;
				var isDone = settled && s.state === 'done';
				var isErr = settled && s.state !== 'done';
				renderSteps( s.log, isDone, isErr );
				if ( ! settled ) {{
					var pct = Math.min( 90, 20 + ( s.log ? s.log.length * 14 : 0 ) );
					setProgress( pct, true );
				}} else {{
					finished = true;
					clearInterval( tickId );
					if ( isDone ) {{
						if ( card ) card.setAttribute( 'data-state', 'done' );
						if ( icon ) icon.innerHTML = '<span class="dashicons dashicons-yes"></span>';
						if ( heading ) heading.textContent = 'WPRS updated to version ' + target;
						if ( subtitle ) subtitle.textContent = 'Your site is now running the latest version.';
						setProgress( 100, false );
						if ( result ) result.innerHTML = '<div class="notice notice-success inline"><p><strong>WPRS updated successfully.</strong> Returning to WPRS Updates\u2026</p></div>';
						if ( backLink ) {{ backLink.href = doneUrl; backLink.textContent = 'Go to WPRS Updates'; }}
						setTimeout( function () {{ window.location.href = doneUrl; }}, 900 );
					}} else {{
						if ( card ) card.setAttribute( 'data-state', 'error' );
						if ( icon ) icon.innerHTML = '<span class="dashicons dashicons-no-alt"></span>';
						if ( heading ) heading.textContent = 'Update did not complete';
						if ( subtitle ) subtitle.textContent = 'Your previous WPRS version remains intact.';
						setProgress( 100, false );
						if ( result ) result.innerHTML = '<div class="notice notice-error inline"><p>' + esc( s.error || 'Installation failed.' ) + '</p></div>';
					}}
					return;
				}}
			}}
			setTimeout( poll, 1000 );
		}} ).catch( function () {{ setTimeout( poll, 1000 ); }} );
	}}
	setTimeout( poll, 500 );
}}() );
</script>
</div>
"#
    ));
    Ok(Some(out))
}

fn lossy_json(bytes: &[u8]) -> String {
    serde_json::to_string(&String::from_utf8_lossy(bytes)).unwrap_or_else(|_| "\"\"".into())
}

/// `?action=wprs-update-status`: the running update's progress as JSON.
pub fn status_response(ctx: &mut Ctx, admin: &Admin) -> Result<Response> {
    let mut headers = page::response_headers(ctx, admin)?;
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
    headers.push((
        "Content-Type".into(),
        "application/json; charset=UTF-8".into(),
    ));
    headers.push(("Cache-Control".into(), "no-store".into()));
    Ok(Response {
        status: 200,
        headers,
        body: updater::status_json(),
    })
}

/// The Dashboard > Updates count: 1 while a wprs release is offered.
pub fn count(ctx: &mut Ctx) -> i64 {
    if active() && updater::offer(ctx).is_some() {
        1
    } else {
        0
    }
}

fn query_has_wprs_updated(ctx: &Ctx) -> bool {
    ctx.request_uri
        .split(|b| *b == b'?')
        .nth(1)
        .and_then(wprs_php::functions::parse_str)
        .and_then(|q| q.get(&Key::from_bytes(b"wprs-updated".to_vec())).cloned())
        .is_some_and(|v| v.to_bool())
}

/// update_nag() for a wprs offer, and the outcome of the last update.
/// `pagenow` is the screen; `can_update` is current_user_can( 'update_core' ).
pub fn admin_notices(ctx: &mut Ctx, pagenow: &str, can_update: bool) -> Result<String> {
    if !active() {
        return Ok(String::new());
    }
    let mut out = String::new();
    let on_updates = pagenow == "update-core.php";
    let mut rendered_done = false;
    if can_update && let Some(last) = updater::last_run() {
        let finished = updater::finished(last.state);
        if finished && !last.dismissed && !updater::running() {
            match last.state {
                State::Done if on_updates => {
                    let text = if last.trigger == "rollback" {
                        format!(
                            "WPRS was rolled back to version {}.",
                            esc_html_text(&last.to)
                        )
                    } else {
                        format!(
                            "WPRS updated successfully to version {}.",
                            esc_html_text(&last.to)
                        )
                    };
                    out.push_str(&format!(
                        "<div class=\"notice notice-success is-dismissible\"><p><strong>{text}</strong></p></div>\n"
                    ));
                    updater::dismiss_last_run();
                    rendered_done = true;
                }
                State::Failed | State::RolledBack => {
                    let error = last.error.as_deref().unwrap_or("Installation failed.");
                    out.push_str(&format!(
                        "<div class=\"notice notice-error\"><p><strong>The WPRS update did not complete.</strong> {}</p></div>\n",
                        esc_html_text(error)
                    ));
                    if on_updates {
                        updater::dismiss_last_run();
                    }
                }
                _ => {}
            }
        }
    }
    if can_update
        && on_updates
        && !rendered_done
        && !updater::running()
        && query_has_wprs_updated(ctx)
    {
        out.push_str(&format!(
            "<div class=\"notice notice-success is-dismissible\"><p><strong>WPRS updated successfully to version {}.</strong></p></div>\n",
            esc_html_text(wprs_update::VERSION)
        ));
    }
    if on_updates || updater::running() {
        return Ok(out);
    }
    let Some(offer) = updater::offer(ctx) else {
        return Ok(out);
    };
    let notes = esc_url(ctx, offer.notes_url.as_bytes())?;
    let version = esc_html_text(&offer.version);
    let msg = if can_update {
        let base = if ctx.is_multisite {
            "network/update-core.php"
        } else {
            "update-core.php"
        };
        let url = crate::login::admin_url(ctx, base, "admin")?;
        let url = esc_url(ctx, &url)?;
        format!(
            "<a href=\"{notes}\">WPRS {version}</a> is available! <a href=\"{url}\" aria-label=\"Please update WPRS now\">Please update now</a>."
        )
    } else {
        format!(
            "<a href=\"{notes}\">WPRS {version}</a> is available! Please notify the site administrator."
        )
    };
    out.push_str(&format!(
        "<div class=\"notice notice-warning update-nag inline\">{msg}</div>\n"
    ));
    Ok(out)
}

/// Result of serving `network/update-core.php` while the updater is active.
pub enum NetworkOutcome {
    /// Denied (`!update_core`).
    Denied,
    /// Full HTTP response (JSON status poll or redirect after toggling auto updates).
    Response(Response),
    /// Inner HTML body to wrap in the network admin chrome.
    Html(String),
}

/// network/update-core.php while the updater is active: the same offer,
/// "Update now", JSON progress poll, auto-update toggle and progress page
/// for the network admin.
pub fn network_screen(ctx: &mut Ctx, admin: &mut Admin, query: &str) -> Result<NetworkOutcome> {
    if !active() {
        return Ok(NetworkOutcome::Denied);
    }
    let request = Request::parse(ctx, query)?;
    let base = "update-core.php";
    let action = match request.get_value_slashed("action") {
        Some(Value::String(a)) => String::from_utf8_lossy(&a).into_owned(),
        _ => String::new(),
    };
    if !admin.can(ctx, "update_core")? {
        return Ok(NetworkOutcome::Denied);
    }
    if action == "wprs-update-status" {
        return Ok(NetworkOutcome::Response(status_response(ctx, admin)?));
    }
    if action == "core-major-auto-updates-settings" {
        let mut location = crate::login::admin_url(ctx, "network/update-core.php", "admin")?;
        if let Some(Value::String(value)) = request.get_value_slashed("value") {
            if !super::options::verify_nonce_field(
                ctx,
                &request,
                "_wpnonce",
                "core-major-auto-updates-nonce",
            )? {
                return Ok(NetworkOutcome::Html(
                    "<div class=\"wrap\"><h1>Update WPRS</h1><p>The link you followed has expired.</p></div>".into(),
                ));
            }
            let saved = match value.as_slice() {
                b"enable" => Some(("enabled", "enabled")),
                b"disable" => Some(("disabled", "disabled")),
                _ => None,
            };
            if let Some((stored, shown)) = saved {
                wprs_options::site::update(
                    ctx,
                    "auto_update_core_major",
                    Value::String(stored.as_bytes().to_vec()),
                )
                .map_err(|e| e.to_string())?;
                location.extend(format!("?core-major-auto-updates-saved={shown}").into_bytes());
            }
        }
        let mut headers = page::response_headers(ctx, admin)?;
        headers.push((
            "Location".into(),
            String::from_utf8_lossy(&location).into_owned(),
        ));
        return Ok(NetworkOutcome::Response(Response {
            status: 302,
            headers,
            body: Vec::new(),
        }));
    }
    if action == "do-core-upgrade" {
        if !super::options::verify_nonce_field(ctx, &request, "_wpnonce", "upgrade-core")? {
            return Ok(NetworkOutcome::Html(
                "<div class=\"wrap\"><h1>Update WPRS</h1><p>The link you followed has expired.</p></div>".into(),
            ));
        }
        return Ok(match do_upgrade(ctx, &request, base)? {
            Some(html) => NetworkOutcome::Html(html),
            None => NetworkOutcome::Html(
                "<div class=\"wrap\"><h1>Update WPRS</h1><p>You have the latest version of WPRS.</p></div>".into(),
            ),
        });
    }
    let force = matches!(request.get_value_slashed("force-check"), Some(v) if v.to_bool());
    maybe_check(ctx, force);
    let mut out = String::from("<div class=\"wrap\"><h1>WPRS Updates</h1>");
    out.push_str(&admin_notices(ctx, "update-core.php", true)?);
    out.push_str(&format!(
        "<h2 class=\"wp-current-version\">Current version: {}</h2>",
        wprs_update::VERSION
    ));
    let check = esc_url(ctx, b"update-core.php?force-check=1")?;
    out.push_str(&format!(
        "<p class=\"update-last-checked\"><a href=\"{check}\">Check again.</a></p>"
    ));
    out.push_str(&auto_update_status(ctx, base)?);
    out.push_str(&preamble(ctx, base)?);
    out.push_str("</div>");
    Ok(NetworkOutcome::Html(out))
}
