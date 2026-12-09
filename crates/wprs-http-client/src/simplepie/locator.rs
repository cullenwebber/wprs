//! Feed discovery from `wp-includes/SimplePie/src/Locator.php`.

use super::misc::is_remote_uri;
use super::sniffer::{Response, Sniffer};
use std::path::Path;

/// `SimplePie\Locator::is_feed()` accepts either a file or a recognized
/// feed MIME type. HTML is additionally accepted when checking discovery links.
pub fn is_feed<R: Response>(file: &R, requested_uri: &[u8], check_html: bool) -> bool {
    if !is_remote_uri(requested_uri) {
        return wprs_php::path_from_bytes(requested_uri).is_some_and(Path::is_file);
    }

    let mime = Sniffer { file }.get_type();
    match mime.as_deref() {
        Some(b"text/html") => check_html,
        Some(
            b"application/rss+xml"
            | b"application/rdf+xml"
            | b"text/rdf"
            | b"application/atom+xml"
            | b"text/xml"
            | b"application/xml"
            | b"application/x-rss+xml",
        ) => true,
        _ => false,
    }
}
