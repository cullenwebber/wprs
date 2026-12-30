//! wp-includes/feed-atom.php, feed-rdf.php and feed-rss.php: the Atom,
//! RSS 1.0 (RDF) and RSS 0.92 posts feeds. Headers come from
//! [`crate::rss2::serve`]; site icons and feed actions refuse.
use crate::content::{self, field, get_the_content_feed, get_the_title_rss};
use crate::rss2::{
    FeedKind, bloginfo_rss, bytes, categories, comments_number, comments_open, document_title,
    get_feed_build_date, option, self_link, take_error, text, the_author, the_generator_of,
    the_guid, the_permalink_rss,
};
use crate::{FeedContext, FeedError, unsupported};
use wprs_hooks::{apply_filters, do_action};
use wprs_php::{Value, date};
use wprs_query::Row;
use wprs_query::wp_query::WpQuery;

/// wp_title_rss() output.
fn wp_title_rss<C: FeedContext>(ctx: &mut C, query: &WpQuery) -> Result<Vec<u8>, FeedError> {
    let title = document_title(ctx, query)?;
    let title = bytes(&apply_filters(
        ctx,
        "get_wp_title_rss",
        text(&title),
        &[text(b"&#8211;")],
    ));
    let title = bytes(&apply_filters(
        ctx,
        "wp_title_rss",
        text(&title),
        &[text(b"&#8211;")],
    ));
    take_error(ctx)?;
    Ok(title)
}

/// html_type_rss() output.
fn html_type_rss<C: FeedContext>(ctx: &mut C) -> Result<&'static [u8], FeedError> {
    // get_bloginfo( 'html_type' ), raw.
    let kind = option(ctx, "html_type")?;
    Ok(if kind.windows(5).any(|w| w == b"xhtml") {
        b"xhtml"
    } else {
        b"html"
    })
}

/// Formats a post's GMT date column with `format` (PHP date syntax).
fn gmt_date(value: &[u8], format: &str) -> Result<Vec<u8>, FeedError> {
    if value == b"0000-00-00 00:00:00" {
        return unsupported("posts without a GMT date");
    }
    match date::parse_mysql_gmt(value).and_then(|ts| date::gmdate(format, ts)) {
        Some(s) => Ok(s.into_bytes()),
        None => unsupported("unparseable post dates"),
    }
}

/// The loop over the feed query's posts: setup_postdata for each post.
fn each_post<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    mut body: impl FnMut(&mut C, &Row) -> Result<Vec<u8>, FeedError>,
) -> Result<Vec<u8>, FeedError> {
    ctx.feed_state().wp_query = Some(std::sync::Arc::new(query.clone()));
    // The feed query's update_post_caches() primed its posts' terms.
    crate::terms::prime_post_terms(ctx, &query.posts)?;
    let mut out = Vec::new();
    // the_post() sets in_the_loop; the loop's end clears it.
    let result = (|| -> Result<(), FeedError> {
        for post in &query.posts {
            ctx.feed_state().media.in_the_loop = true;
            ctx.feed_state().post = Some(post.clone());
            content::setup_postdata(ctx, query, post);
            out.extend(body(ctx, post)?);
        }
        Ok(())
    })();
    ctx.feed_state().media.in_the_loop = false;
    ctx.feed_state().post = None;
    result.map(|()| out)
}

fn xml_declaration(charset: &[u8]) -> Vec<u8> {
    [
        b"<?xml version=\"1.0\" encoding=\"".as_slice(),
        charset,
        b"\"?>",
    ]
    .concat()
}

/// feed-atom.php.
pub fn atom<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    charset: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let mut out = xml_declaration(charset);
    do_action(ctx, "rss_tag_pre", &[text(b"atom")]);
    out.extend_from_slice(b"<feed\n\txmlns=\"http://www.w3.org/2005/Atom\"\n\txml:lang=\"");
    out.extend(bloginfo_rss(ctx, "language")?);
    out.extend_from_slice(b"\"\n\t");
    out.extend(crate::content::wp_feed_namespaces(ctx, "atom")?);
    do_action(ctx, "atom_ns", &[]);
    out.extend_from_slice(b">\n\t<title type=\"text\">");
    out.extend(wp_title_rss(ctx, query)?);
    out.extend_from_slice(b"</title>\n\t<subtitle type=\"text\">");
    out.extend(bloginfo_rss(ctx, "description")?);
    out.extend_from_slice(b"</subtitle>\n\n\t<updated>");
    out.extend(get_feed_build_date(ctx, query, "Y-m-d\\TH:i:s\\Z")?);
    out.extend_from_slice(b"</updated>\n\n\t<link rel=\"alternate\" type=\"");
    let html_type = bloginfo_rss(ctx, "html_type")?;
    out.extend(&html_type);
    out.extend_from_slice(b"\" href=\"");
    out.extend(bloginfo_rss(ctx, "url")?);
    out.extend_from_slice(b"\" />\n\t<id>");
    // bloginfo( 'atom_url' ): get_feed_link( 'atom' ) through bloginfo_url.
    let atom_url = crate::permalinks::get_feed_link(ctx, "atom")?;
    let atom_url = bytes(&apply_filters(
        ctx,
        "bloginfo_url",
        text(&atom_url),
        &[text(b"atom_url")],
    ));
    take_error(ctx)?;
    out.extend(atom_url);
    out.extend_from_slice(b"</id>\n\t<link rel=\"self\" type=\"application/atom+xml\" href=\"");
    out.extend(self_link(ctx)?);
    out.extend_from_slice(b"\" />\n\n\t");
    // atom_head: the_generator( 'atom' ), then atom_site_icon().
    do_action(ctx, "atom_head", &[]);
    take_error(ctx)?;
    out.extend(the_generator_of(ctx, "atom")?);
    let icon = ctx.site_icon_url(32)?;
    out.extend_from_slice(
        crate::feed_tags_compat::atom_site_icon(Some(&String::from_utf8_lossy(&icon))).as_bytes(),
    );
    let use_excerpt = wprs_options::get(ctx, "rss_use_excerpt", None)?.to_bool();
    let type_rss = html_type_rss(ctx)?;
    out.extend(each_post(ctx, query, |ctx, post| {
        let mut out = b"\t<entry>\n\t\t<author>\n\t\t\t<name>".to_vec();
        let author_name = the_author(ctx, post)?;
        out.extend(escape_xml_angle_brackets(&author_name));
        out.extend_from_slice(b"</name>\n\t\t\t");
        // get_the_author_meta( 'url' ) of the post author.
        let author = Value::String(field(post, "post_author")).to_int();
        let prefix = ctx.table_prefix();
        let url = ctx
            .query_column(&format!(
                "SELECT user_url FROM {prefix}users WHERE ID = {author} LIMIT 1"
            ))?
            .into_iter()
            .next()
            .unwrap_or_default();
        let url = apply_filters(
            ctx,
            "get_the_author_user_url",
            text(&url),
            &[Value::Int(author), Value::Bool(false)],
        );
        take_error(ctx)?;
        if url.to_bool() {
            // the_author_meta( 'url' ): a second lookup through both filters.
            let url = apply_filters(
                ctx,
                "get_the_author_user_url",
                url,
                &[Value::Int(author), Value::Bool(false)],
            );
            let url = bytes(&apply_filters(
                ctx,
                "the_author_url",
                url,
                &[Value::Bool(false)],
            ));
            take_error(ctx)?;
            out.extend_from_slice(b"\t\t\t\t<uri>");
            out.extend(content::esc_url(ctx, &url)?);
            out.extend_from_slice(b"</uri>\n\t\t\t\t");
        }
        do_action(ctx, "atom_author", &[]);
        take_error(ctx)?;
        out.extend_from_slice(b"\t\t</author>\n\n\t\t<title type=\"");
        out.extend_from_slice(type_rss);
        out.extend_from_slice(b"\"><![CDATA[");
        let title_rss = get_the_title_rss(ctx, post)?;
        out.extend(escape_cdata(&title_rss));
        out.extend_from_slice(b"]]></title>\n\t\t<link rel=\"alternate\" type=\"");
        out.extend(&html_type);
        out.extend_from_slice(b"\" href=\"");
        let permalink = the_permalink_rss(ctx, post)?;
        out.extend(&permalink);
        out.extend_from_slice(b"\" />\n\n\t\t<id>");
        out.extend(the_guid(ctx, post)?);
        out.extend_from_slice(b"</id>\n\t\t<updated>");
        let modified = gmt_date(&field(post, "post_modified_gmt"), "Y-m-d\\TH:i:s\\Z")?;
        out.extend(bytes(&apply_filters(
            ctx,
            "get_post_modified_time",
            Value::String(modified),
            &[text(b"Y-m-d\\TH:i:s\\Z"), Value::Bool(true)],
        )));
        out.extend_from_slice(b"</updated>\n\t\t<published>");
        let published = gmt_date(&field(post, "post_date_gmt"), "Y-m-d\\TH:i:s\\Z")?;
        out.extend(bytes(&apply_filters(
            ctx,
            "get_post_time",
            Value::String(published),
            &[text(b"Y-m-d\\TH:i:s\\Z"), Value::Bool(true)],
        )));
        take_error(ctx)?;
        out.extend_from_slice(b"</published>\n\t\t");
        out.extend(categories(ctx, post, FeedKind::Atom)?);
        out.extend_from_slice(b"\n\t\t<summary type=\"");
        out.extend_from_slice(type_rss);
        out.extend_from_slice(b"\"><![CDATA[");
        let excerpt_rss = content::the_excerpt_rss(ctx, post)?;
        out.extend(escape_cdata(&excerpt_rss));
        out.extend_from_slice(b"]]></summary>\n\n\t\t");
        if !use_excerpt {
            out.extend_from_slice(b"\t\t\t<content type=\"");
            out.extend_from_slice(type_rss);
            out.extend_from_slice(b"\" xml:base=\"");
            out.extend(the_permalink_rss(ctx, post)?);
            out.extend_from_slice(b"\"><![CDATA[");
            let content_feed = get_the_content_feed(ctx, post, b"atom")?;
            out.extend(escape_cdata(&content_feed));
            out.extend_from_slice(b"]]></content>\n\t\t");
        }
        out.extend_from_slice(b"\n\t\t");
        out.extend(crate::rss2::atom_enclosure(ctx, post)?);
        do_action(ctx, "atom_entry", &[]);
        take_error(ctx)?;
        let count = comments_number(ctx, post);
        if count != 0 || comments_open(ctx, post)? {
            out.extend_from_slice(b"\t\t\t<link rel=\"replies\" type=\"");
            out.extend(&html_type);
            out.extend_from_slice(b"\" href=\"");
            out.extend(the_permalink_rss(ctx, post)?);
            out.extend_from_slice(b"#comments\" thr:count=\"");
            out.extend(comments_number(ctx, post).to_string().into_bytes());
            out.extend_from_slice(
                b"\" />\n\t\t\t<link rel=\"replies\" type=\"application/atom+xml\" href=\"",
            );
            let link = crate::permalinks::get_post_comments_feed_link_for(ctx, post, "atom")?;
            out.extend(content::esc_url(ctx, &link)?);
            out.extend_from_slice(b"\" thr:count=\"");
            out.extend(comments_number(ctx, post).to_string().into_bytes());
            out.extend_from_slice(b"\" />\n\t\t\t<thr:total>");
            out.extend(comments_number(ctx, post).to_string().into_bytes());
            out.extend_from_slice(b"</thr:total>\n\t\t");
        }
        out.extend_from_slice(b"\t</entry>\n\t");
        Ok(out)
    })?);
    out.extend_from_slice(b"</feed>\n");
    Ok(out)
}

/// feed-rdf.php.
pub fn rdf<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    charset: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let mut out = xml_declaration(charset);
    do_action(ctx, "rss_tag_pre", &[text(b"rdf")]);
    out.extend_from_slice(b"<rdf:RDF\n\txmlns=\"http://purl.org/rss/1.0/\"\n\t");
    out.extend(crate::content::wp_feed_namespaces(ctx, "rdf")?);
    do_action(ctx, "rdf_ns", &[]);
    out.extend_from_slice(b">\n<channel rdf:about=\"");
    let url = bloginfo_rss(ctx, "url")?;
    out.extend(&url);
    out.extend_from_slice(b"\">\n\t<title>");
    out.extend(wp_title_rss(ctx, query)?);
    out.extend_from_slice(b"</title>\n\t<link>");
    out.extend(bloginfo_rss(ctx, "url")?);
    out.extend_from_slice(b"</link>\n\t<description>");
    out.extend(bloginfo_rss(ctx, "description")?);
    out.extend_from_slice(b"</description>\n\t<dc:date>");
    out.extend(get_feed_build_date(ctx, query, "Y-m-d\\TH:i:s\\Z")?);
    out.extend_from_slice(b"\t</dc:date>\n\t<sy:updatePeriod>\n\t");
    out.extend(bytes(&apply_filters(
        ctx,
        "rss_update_period",
        text(b"hourly"),
        &[],
    )));
    out.extend_from_slice(b"\t</sy:updatePeriod>\n\t<sy:updateFrequency>\n\t");
    out.extend(bytes(&apply_filters(
        ctx,
        "rss_update_frequency",
        text(b"1"),
        &[],
    )));
    out.extend_from_slice(
        b"\t</sy:updateFrequency>\n\t<sy:updateBase>2000-01-01T12:00+00:00</sy:updateBase>\n\t",
    );
    // rdf_header: the_generator( 'rdf' ).
    do_action(ctx, "rdf_header", &[]);
    take_error(ctx)?;
    out.extend(the_generator_of(ctx, "rdf")?);
    out.extend_from_slice(b"\t<items>\n\t\t<rdf:Seq>\n\t\t");
    out.extend(each_post(ctx, query, |ctx, post| {
        let mut out = b"\t\t\t<rdf:li rdf:resource=\"".to_vec();
        out.extend(the_permalink_rss(ctx, post)?);
        out.extend_from_slice(b"\"/>\n\t\t");
        Ok(out)
    })?);
    out.extend_from_slice(b"\t\t</rdf:Seq>\n\t</items>\n</channel>\n");
    let use_excerpt = wprs_options::get(ctx, "rss_use_excerpt", None)?.to_bool();
    // rewind_posts(); while ( have_posts() ) : the_post();
    out.extend(each_post(ctx, query, |ctx, post| {
        let mut out = b"<item rdf:about=\"".to_vec();
        let permalink = the_permalink_rss(ctx, post)?;
        out.extend(&permalink);
        out.extend_from_slice(b"\">\n\t<title>");
        out.extend(get_the_title_rss(ctx, post)?);
        out.extend_from_slice(b"</title>\n\t<link>");
        out.extend(the_permalink_rss(ctx, post)?);
        out.extend_from_slice(b"</link>\n\n\t<dc:creator><![CDATA[");
        let rdf_author = the_author(ctx, post)?;
        out.extend(escape_cdata(&rdf_author));
        out.extend_from_slice(b"]]></dc:creator>\n\t<dc:date>");
        // mysql2date( 'Y-m-d\TH:i:s\Z', $post->post_date_gmt, false ).
        out.extend(gmt_date(&field(post, "post_date_gmt"), "Y-m-d\\TH:i:s\\Z")?);
        out.extend_from_slice(b"</dc:date>\n\t");
        out.extend(categories(ctx, post, FeedKind::Rdf)?);
        out.extend_from_slice(b"\n\t");
        out.extend_from_slice(b"\t\t<description><![CDATA[");
        let rdf_excerpt = content::the_excerpt_rss(ctx, post)?;
        out.extend(escape_cdata(&rdf_excerpt));
        out.extend_from_slice(b"]]></description>\n\t");
        if !use_excerpt {
            out.extend_from_slice(b"\t<content:encoded><![CDATA[");
            let rdf_content = get_the_content_feed(ctx, post, b"rdf")?;
            out.extend(escape_cdata(&rdf_content));
            out.extend_from_slice(b"]]></content:encoded>\n\t");
        }
        do_action(ctx, "rdf_item", &[]);
        take_error(ctx)?;
        out.extend_from_slice(b"\n\t</item>\n");
        Ok(out)
    })?);
    out.extend_from_slice(b"</rdf:RDF>\n");
    Ok(out)
}

fn escape_cdata(bytes: &[u8]) -> Vec<u8> {
    if !bytes.windows(3).any(|w| w == b"]]>") {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i..i + 3) == Some(b"]]>") {
            out.extend_from_slice(b"]]&gt;");
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn escape_xml_angle_brackets(bytes: &[u8]) -> Vec<u8> {
    if !bytes.iter().any(|&b| b == b'<' || b == b'>') {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len() + 8);
    for &b in bytes {
        match b {
            b'<' => out.extend_from_slice(b"&lt;"),
            b'>' => out.extend_from_slice(b"&gt;"),
            _ => out.push(b),
        }
    }
    out
}

/// feed-rss.php (RSS 0.92).
pub fn rss<C: FeedContext>(
    ctx: &mut C,
    query: &WpQuery,
    charset: &[u8],
) -> Result<Vec<u8>, FeedError> {
    let mut out = xml_declaration(charset);
    out.extend_from_slice(b"<rss version=\"0.92\">\n<channel>\n\t<title>");
    out.extend(wp_title_rss(ctx, query)?);
    out.extend_from_slice(b"</title>\n\t<link>");
    out.extend(bloginfo_rss(ctx, "url")?);
    out.extend_from_slice(b"</link>\n\t<description>");
    out.extend(bloginfo_rss(ctx, "description")?);
    out.extend_from_slice(b"</description>\n\t<lastBuildDate>");
    out.extend(get_feed_build_date(ctx, query, "D, d M Y H:i:s +0000")?);
    out.extend_from_slice(
        b"</lastBuildDate>\n\t<docs>http://backend.userland.com/rss092</docs>\n\t<language>",
    );
    out.extend(bloginfo_rss(ctx, "language")?);
    out.extend_from_slice(b"</language>\n\t");
    // rss_head: the_generator( 'comment' ).
    do_action(ctx, "rss_head", &[]);
    take_error(ctx)?;
    out.extend(the_generator_of(ctx, "comment")?);
    out.extend_from_slice(b"\n");
    out.extend(each_post(ctx, query, |ctx, post| {
        let mut out = b"\t<item>\n\t\t<title>".to_vec();
        out.extend(get_the_title_rss(ctx, post)?);
        out.extend_from_slice(b"</title>\n\t\t<description><![CDATA[");
        let rss_excerpt = content::the_excerpt_rss(ctx, post)?;
        out.extend(escape_cdata(&rss_excerpt));
        out.extend_from_slice(b"]]></description>\n\t\t<link>");
        out.extend(the_permalink_rss(ctx, post)?);
        out.extend_from_slice(b"</link>\n\t\t");
        do_action(ctx, "rss_item", &[]);
        take_error(ctx)?;
        out.extend_from_slice(b"\t</item>\n");
        Ok(out)
    })?);
    out.extend_from_slice(b"</channel>\n</rss>\n");
    Ok(out)
}
