//! includes/locations/class-acf-location-post-format.php.

use super::LocationType;
use super::abstract_acf_location::compare_to_rule;
use crate::wp::php::{self, Value, s};
use crate::wp::{ScfContext, db, post};

pub fn location_type<C: ScfContext>() -> LocationType<C> {
    LocationType {
        name: "post_format",
        label: "Post Format",
        category: "post",
        object_type: "post",
        match_rule: match_rule::<C>,
    }
}

/// `ACF_Location_Post_Format::match()`.
pub fn match_rule<C: ScfContext>(cx: &mut C, rule: &Value, screen: &Value, _group: &Value) -> bool {
    let post_format = if php::isset(screen, "post_format") {
        php::at(screen, "post_format")
    } else if php::isset(screen, "post_id") {
        let post_id = php::at(screen, "post_id").to_int();
        let post_type = post::get_post_type(cx, post_id).unwrap_or_default();
        let sql = format!(
            "SELECT t.slug FROM {} t INNER JOIN {} tt ON t.term_id = tt.term_id INNER JOIN {} tr ON tt.term_taxonomy_id = tr.term_taxonomy_id WHERE tt.taxonomy = 'post_format' AND tr.object_id = {post_id} LIMIT 1",
            db::table(cx, "terms"),
            db::table(cx, "term_taxonomy"),
            db::table(cx, "term_relationships")
        );
        let fmt = db::rows(cx, &sql)
            .first()
            .map(|r| db::col(r, "slug"))
            .and_then(|slug| slug.strip_prefix("post-format-").map(str::to_string));
        match fmt {
            Some(f) if !f.is_empty() => s(&f),
            _ if post_type == "post" => s("standard"),
            _ => Value::Bool(false),
        }
    } else {
        return false;
    };
    compare_to_rule(&post_format, rule)
}
