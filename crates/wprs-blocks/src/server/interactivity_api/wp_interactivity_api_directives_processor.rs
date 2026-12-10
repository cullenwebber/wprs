//! Port of `wp-includes/interactivity-api/class-wp-interactivity-api-directives-processor.php`
//! (`WP_Interactivity_API_Directives_Processor`): a tag processor with balanced-tag helpers.

use wprs_blocks::registries::DoingItWrong;
use wprs_formatting::escaping::{EscapeContext, esc_html};
use wprs_html::processor::Processor;
use wprs_html::tag_processor::{Query, TagProcessor};

/// `const TAGS_THAT_DONT_VISIT_CLOSER_TAG`
pub const TAGS_THAT_DONT_VISIT_CLOSER_TAG: [&str; 8] = [
    "SCRIPT", "IFRAME", "NOEMBED", "NOFRAMES", "STYLE", "TEXTAREA", "TITLE", "XMP",
];

pub struct DirectivesProcessor {
    pub p: TagProcessor,
    counter: usize,
}

impl DirectivesProcessor {
    pub fn new(html: &[u8]) -> Self {
        Self {
            p: TagProcessor::new(html.to_vec()),
            counter: 0,
        }
    }

    /// `get_balanced_tag_bookmarks()`: the opener and closer bookmark names, or `None`.
    fn get_balanced_tag_bookmarks(&mut self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.counter += 1;
        let opener = format!("opener_tag_of_balanced_tag_{}", self.counter).into_bytes();
        self.p.set_bookmark(&opener);
        if !self.next_balanced_tag_closer_tag() {
            self.p.release_bookmark(&opener);
            return None;
        }
        self.counter += 1;
        let closer = format!("closer_tag_of_balanced_tag_{}", self.counter).into_bytes();
        self.p.set_bookmark(&closer);
        Some((opener, closer))
    }

    /// `get_after_opener_tag_and_before_closer_tag_positions( $rewind = false )`
    fn positions(&mut self, rewind: bool) -> Option<(usize, usize)> {
        self.p.get_updated_html();
        let (opener, closer) = self.get_balanced_tag_bookmarks()?;
        let (o_start, o_len) = self.p.bookmark_span(&opener)?;
        let (c_start, _) = self.p.bookmark_span(&closer)?;
        let after_opener = o_start + o_len;
        if rewind {
            self.p.seek(&opener);
        }
        self.p.release_bookmark(&opener);
        self.p.release_bookmark(&closer);
        Some((after_opener, c_start))
    }

    /// `get_content_between_balanced_template_tags()`: `None` is `null`.
    pub fn get_content_between_balanced_template_tags(&mut self) -> Option<Vec<u8>> {
        if self.p.get_tag().as_deref() != Some(b"TEMPLATE") {
            return None;
        }
        let (after, before) = self.positions(false)?;
        let html = self.p.get_updated_html();
        html.get(after..before).map(<[u8]>::to_vec)
    }

    /// `set_content_between_balanced_tags( string $new_content )`
    pub fn set_content_between_balanced_tags<C: EscapeContext>(
        &mut self,
        ctx: &mut C,
        new_content: &[u8],
    ) -> bool {
        let Some((after, before)) = self.positions(true) else {
            return false;
        };
        let escaped = esc_html(ctx, new_content)
            .map(|v| v.to_string_bytes())
            .unwrap_or_default();
        self.p
            .replace_span_signed(after, before as isize - after as isize, &escaped);
        true
    }

    /// `skip_to_balanced_tag_closer( string $new_content )` (WordPress 7.2).
    ///
    /// Moves to the matching closer tag of the current opener tag and replaces
    /// the content between them with `$new_content` verbatim (no HTML escaping,
    /// no rewind).
    pub fn skip_to_balanced_tag_closer(&mut self, new_content: &[u8]) -> bool {
        let Some((opener, closer)) = self.get_balanced_tag_bookmarks() else {
            return false;
        };
        let Some((o_start, o_len)) = self.p.bookmark_span(&opener) else {
            self.p.release_bookmark(&opener);
            self.p.release_bookmark(&closer);
            return false;
        };
        let Some((c_start, _)) = self.p.bookmark_span(&closer) else {
            self.p.release_bookmark(&opener);
            self.p.release_bookmark(&closer);
            return false;
        };
        let after_opener = o_start + o_len;
        self.p.release_bookmark(&opener);
        self.p.release_bookmark(&closer);
        self.p.replace_span_signed(
            after_opener,
            c_start as isize - after_opener as isize,
            new_content,
        );
        true
    }

    /// `append_content_after_template_tag_closer( string $new_content )`
    pub fn append_content_after_template_tag_closer(&mut self, new_content: &[u8]) -> bool {
        if new_content.is_empty()
            || new_content == b"0"
            || self.p.get_tag().as_deref() != Some(b"TEMPLATE")
            || !self.p.is_tag_closer()
        {
            return false;
        }
        self.p.get_updated_html();
        let name = b"append_content_after_template_tag_closer";
        self.p.set_bookmark(name);
        let Some((start, length)) = self.p.bookmark_span(name) else {
            return false;
        };
        self.p.release_bookmark(name);
        self.p.replace_span(start + length, 0, new_content);
        true
    }

    /// `skip_to_tag_closer()`
    pub fn skip_to_tag_closer(&mut self, notices: &mut Vec<DoingItWrong>) -> bool {
        let mut depth = 1i64;
        let tag_name = self.p.get_tag();
        let visit = Query {
            visit_closers: true,
            ..Query::default()
        };
        while depth > 0 && self.p.next_tag(Some(&visit)) {
            if !self.p.is_tag_closer()
                && self
                    .p
                    .get_attribute_names_with_prefix(b"data-wp-")
                    .is_some_and(|names| !names.is_empty())
            {
                notices.push(DoingItWrong {
                    function: "WP_Interactivity_API_Directives_Processor::skip_to_tag_closer".into(),
                    message: format!(
                        "Interactivity directives were detected inside an incompatible {} tag. These directives will be ignored in the server side render.",
                        String::from_utf8_lossy(tag_name.as_deref().unwrap_or_default())
                    ),
                    version: "6.6.0".into(),
                });
            }
            if self.p.get_tag() == tag_name {
                if self.p.has_self_closing_flag() {
                    continue;
                }
                depth += if self.p.is_tag_closer() { -1 } else { 1 };
            }
        }
        depth == 0
    }

    /// `next_balanced_tag_closer_tag()`
    pub fn next_balanced_tag_closer_tag(&mut self) -> bool {
        let mut depth = 0i64;
        let tag_name = self.p.get_tag();
        if !self.has_and_visits_its_closer_tag() {
            return false;
        }
        let query = Query {
            tag_name: tag_name.clone(),
            visit_closers: true,
            ..Query::default()
        };
        while self.p.next_tag(Some(&query)) {
            if !self.p.is_tag_closer() {
                depth += 1;
                continue;
            }
            if depth == 0 {
                return true;
            }
            depth -= 1;
        }
        false
    }

    /// `has_and_visits_its_closer_tag()`
    pub fn has_and_visits_its_closer_tag(&self) -> bool {
        match self.p.get_tag() {
            None => false,
            Some(tag) => {
                !Processor::is_void(&tag)
                    && !TAGS_THAT_DONT_VISIT_CLOSER_TAG
                        .iter()
                        .any(|t| t.as_bytes() == tag.as_slice())
            }
        }
    }
}
