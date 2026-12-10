//! wp-includes/html-api/class-wp-html-processor.php.
//!
//! Byte-oriented port of WP_HTML_Processor: the HTML5 tree-construction
//! algorithm over the tag processor's tokens, with the stack of open elements,
//! active formatting elements, virtual nodes and breadcrumbs. Markup the PHP
//! class cannot parse stops with an explicit error (`bail`), exactly where PHP
//! stops. PHP's `_doing_it_wrong` and `wp_trigger_error` notices are recorded
//! in [`Processor::diagnostics`] instead of being raised.
//!
//! The class constants and the `PROCESS_*` step modes keep PHP's names.
mod steps_body;
mod steps_head;
mod steps_misc;
mod steps_table;
mod tokens;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

pub use tokens::{
    ActiveFormattingElements, InsertionMode, OpenElements, Operation, Provenance, StackEvent, Tok,
    Token,
};
use tokens::{H1_THROUGH_H6, ProcessorState, ReleaseQueue, is_h1_to_h6};

use crate::doctype::{CompatibilityMode, DoctypeInfo};
pub use crate::tag_processor::Diagnostic;
use crate::tag_processor::{
    Attribute, AttributeValue, CommentType, SeekPrep, State as ParserState, TagProcessor,
    TextClassification,
};

pub const ERROR_UNSUPPORTED: &str = "unsupported";
pub const ERROR_EXCEEDED_MAX_BOOKMARKS: &str = "exceeded-max-bookmarks";
const MAX_BOOKMARKS: usize = 10_000;

/// Why a step stopped: WP_HTML_Unsupported_Exception, or the plain
/// Exception thrown when no bookmark can be allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Halt {
    Unsupported,
    MaxBookmarks,
}
type Step = Result<bool, Halt>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeToProcess {
    ProcessNextNode,
    ReprocessCurrentNode,
    ProcessCurrentNode,
}
use NodeToProcess::{ProcessNextNode, ReprocessCurrentNode};

/// WP_HTML_Unsupported_Exception
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedException {
    pub message: String,
    pub token_name: Vec<u8>,
    pub token_at: usize,
    pub token: Vec<u8>,
    pub stack_of_open_elements: Vec<Vec<u8>>,
    pub active_formatting_elements: Vec<Vec<u8>>,
}

/// The `$query` of next_tag().
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub tag_name: Option<Vec<u8>>,
    pub class_name: Option<Vec<u8>>,
    pub breadcrumbs: Option<Vec<Vec<u8>>>,
    pub match_offset: Option<i64>,
    pub visit_closers: bool,
}

pub struct Processor {
    pub(crate) tp: TagProcessor,
    state: ProcessorState,
    bookmark_counter: u64,
    last_error: Option<&'static str>,
    unsupported_exception: Option<UnsupportedException>,
    release_queue: ReleaseQueue,
    element_queue: VecDeque<StackEvent>,
    breadcrumbs: Vec<Vec<u8>>,
    current_element: Option<StackEvent>,
    context_node: Option<Tok>,
    pending_step: Option<NodeToProcess>,
}

/// get_next_char() of PHP's ext/standard/html.c for UTF-8: the length of the
/// valid character at the start of `rest`, or the number of bytes PHP skips
/// for the invalid sequence there.
fn php_utf8_char(rest: &[u8]) -> Result<usize, usize> {
    let lead = |c: u8| c < 0x80 || (0xC2..=0xF4).contains(&c);
    let trail = |c: u8| (0x80..=0xBF).contains(&c);
    let avail = rest.len();
    let c = rest[0];
    if c < 0xC2 {
        Err(1)
    } else if c < 0xE0 {
        if avail < 2 {
            return Err(1);
        }
        if !trail(rest[1]) {
            return Err(if lead(rest[1]) { 1 } else { 2 });
        }
        Ok(2)
    } else if c < 0xF0 {
        if avail < 3 || !trail(rest[1]) || !trail(rest[2]) {
            return Err(if avail < 2 || lead(rest[1]) {
                1
            } else if avail < 3 || lead(rest[2]) {
                2
            } else {
                3
            });
        }
        let cp = (u32::from(c & 0x0f) << 12)
            | (u32::from(rest[1] & 0x3f) << 6)
            | u32::from(rest[2] & 0x3f);
        if cp < 0x800 || (0xD800..=0xDFFF).contains(&cp) {
            return Err(3);
        }
        Ok(3)
    } else if c < 0xF5 {
        if avail < 4 || !trail(rest[1]) || !trail(rest[2]) || !trail(rest[3]) {
            return Err(if avail < 2 || lead(rest[1]) {
                1
            } else if avail < 3 || lead(rest[2]) {
                2
            } else if avail < 4 || lead(rest[3]) {
                3
            } else {
                4
            });
        }
        let cp = (u32::from(c & 0x07) << 18)
            | (u32::from(rest[1] & 0x3f) << 12)
            | (u32::from(rest[2] & 0x3f) << 6)
            | u32::from(rest[3] & 0x3f);
        if !(0x10000..=0x10FFFF).contains(&cp) {
            return Err(4);
        }
        Ok(4)
    } else {
        Err(1)
    }
}

fn strip_ws(label: &[u8]) -> &[u8] {
    let ws = b" \t\x0c\r\n";
    let start = label
        .iter()
        .position(|c| !ws.contains(c))
        .unwrap_or(label.len());
    let end = label
        .iter()
        .rposition(|c| !ws.contains(c))
        .map_or(start, |p| p + 1);
    &label[start..end]
}

impl Processor {
    fn new(html: Vec<u8>) -> Self {
        let mut tp = TagProcessor::new(html);
        tp.set_max_bookmarks(MAX_BOOKMARKS);
        Self {
            tp,
            state: ProcessorState::default(),
            bookmark_counter: 0,
            last_error: None,
            unsupported_exception: None,
            release_queue: Rc::new(RefCell::new(Vec::new())),
            element_queue: VecDeque::new(),
            breadcrumbs: Vec::new(),
            current_element: None,
            context_node: None,
            pending_step: None,
        }
    }

    /// Notices PHP would raise, in order (the tag processor's and this class's).
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.tp.diagnostics
    }

    fn doing_it_wrong(&mut self, function: &'static str, message: impl Into<String>) {
        self.tp.diagnostics.push(Diagnostic {
            function,
            message: message.into(),
        });
    }

    /// PHP releases a token's bookmark when the token is destroyed.
    fn flush_released_bookmarks(&mut self) {
        let released: Vec<Vec<u8>> = self.release_queue.borrow_mut().drain(..).collect();
        for name in released {
            self.tp.release_bookmark(&name);
        }
    }

    /// WP_HTML_Processor::create_fragment
    pub fn create_fragment(
        html: impl Into<Vec<u8>>,
        context: &[u8],
        encoding: &str,
    ) -> Option<Self> {
        if context != b"<body>" || encoding != "UTF-8" {
            return None;
        }
        let mut doctype_and_context = b"<!DOCTYPE html>".to_vec();
        doctype_and_context.extend_from_slice(context);
        let mut context_processor = Self::create_full_parser(doctype_and_context, encoding)?;
        while context_processor.next_tag(None) {
            if !context_processor.is_virtual() {
                context_processor.set_bookmark(b"final_node");
            }
        }
        if !context_processor.has_bookmark(b"final_node") || !context_processor.seek(b"final_node")
        {
            return None;
        }
        context_processor.create_fragment_at_current_node(html.into())
    }

    /// WP_HTML_Processor::create_full_parser
    pub fn create_full_parser(
        html: impl Into<Vec<u8>>,
        known_definite_encoding: &str,
    ) -> Option<Self> {
        if known_definite_encoding != "UTF-8" {
            return None;
        }
        let mut processor = Self::new(html.into());
        processor.state.encoding = Some("UTF-8");
        processor.state.encoding_confidence = "certain";
        Some(processor)
    }

    fn create_fragment_at_current_node(&mut self, html: Vec<u8>) -> Option<Self> {
        if self.get_token_type().as_deref() != Some(b"#tag") || self.is_tag_closer() {
            self.doing_it_wrong(
                "WP_HTML_Processor::create_fragment_at_current_node",
                "The context element must be a start tag.",
            );
            return None;
        }
        let current = self.current_element.as_ref()?.token.clone();
        let tag_name = current.node_name.clone();
        let namespace = current.namespace();
        if namespace == "html" && Self::is_void(&tag_name) {
            self.doing_it_wrong(
                "WP_HTML_Processor::create_fragment_at_current_node",
                format!(
                    "The context element cannot be a void element, found \"{}\".",
                    String::from_utf8_lossy(&tag_name)
                ),
            );
            return None;
        }
        if namespace == "html"
            && matches!(
                &tag_name[..],
                b"IFRAME"
                    | b"NOEMBED"
                    | b"NOFRAMES"
                    | b"SCRIPT"
                    | b"STYLE"
                    | b"TEXTAREA"
                    | b"TITLE"
                    | b"XMP"
                    | b"PLAINTEXT"
            )
        {
            self.doing_it_wrong(
                "WP_HTML_Processor::create_fragment_at_current_node",
                format!(
                    "The context element \"{}\" is not supported.",
                    String::from_utf8_lossy(&tag_name)
                ),
            );
            return None;
        }

        let mut fragment = Self::new(html);
        fragment.tp.set_quirks_mode(self.tp.quirks_mode());
        fragment.tp.put_bookmark(b"root-node", 0, 0);
        let root_node = Token::new(Some(b"root-node"), b"HTML", false, None);
        fragment.stack_push(root_node);

        fragment.tp.put_bookmark(b"context-node", 0, 0);
        let context_node = current.detached_clone(Some(b"context-node"));
        fragment.breadcrumbs = vec![b"HTML".to_vec(), context_node.node_name.clone()];
        if context_node.node_name == b"TEMPLATE" {
            fragment
                .state
                .stack_of_template_insertion_modes
                .push(InsertionMode::InTemplate);
        }
        fragment.context_node = Some(context_node);
        fragment.reset_insertion_mode_appropriately();

        for element in self.state.open.stack.iter().rev() {
            if element.node_name == b"FORM" && element.namespace() == "html" {
                fragment.state.form_element = Some(element.detached_clone(None));
                break;
            }
        }
        fragment.state.encoding_confidence = "irrelevant";
        fragment
            .tp
            .change_parsing_namespace(if current.integration_node_type().is_some() {
                "html"
            } else {
                namespace
            });
        Some(fragment)
    }

    /// WP_HTML_Processor::bail
    fn bail<T>(&mut self, message: &str) -> Result<T, Halt> {
        let current = self.state.current_token.clone();
        let (name, here) = match &current {
            Some(token) => (
                token.node_name.clone(),
                token
                    .bookmark_name
                    .as_ref()
                    .and_then(|b| self.tp.bookmark_span(b)),
            ),
            None => (Vec::new(), None),
        };
        let (start, length) = here.unwrap_or((0, 0));
        let html = self.tp.raw_html();
        let token = html
            .get(start..(start + length).min(html.len()))
            .unwrap_or(&[])
            .to_vec();
        let open_elements = self
            .state
            .open
            .stack
            .iter()
            .map(|item| item.node_name.clone())
            .collect();
        let active_formats = self
            .state
            .active
            .stack
            .iter()
            .map(|item| item.node_name.clone())
            .collect();
        self.last_error = Some(ERROR_UNSUPPORTED);
        self.unsupported_exception = Some(UnsupportedException {
            message: message.to_string(),
            token_name: name,
            token_at: start,
            token,
            stack_of_open_elements: open_elements,
            active_formatting_elements: active_formats,
        });
        Err(Halt::Unsupported)
    }

    pub fn get_last_error(&self) -> Option<&'static str> {
        self.last_error
    }

    pub fn get_unsupported_exception(&self) -> Option<&UnsupportedException> {
        self.unsupported_exception.as_ref()
    }

    /// WP_HTML_Processor::next_tag. `query` of `None` is PHP's `null`.
    pub fn next_tag(&mut self, query: Option<&Query>) -> bool {
        let visit_closers = query.is_some_and(|q| q.visit_closers);
        let Some(query) = query else {
            while self.next_token() {
                if self.get_token_type().as_deref() != Some(b"#tag") {
                    continue;
                }
                if !self.is_tag_closer() || visit_closers {
                    return true;
                }
            }
            return false;
        };
        let tag_name = query.tag_name.as_ref().map(|t| t.to_ascii_uppercase());
        let needs_class = query.class_name.clone();
        let Some(breadcrumbs) = &query.breadcrumbs else {
            while self.next_token() {
                if self.get_token_type().as_deref() != Some(b"#tag") {
                    continue;
                }
                if let Some(tag_name) = &tag_name
                    && Some(tag_name) != self.get_token_name().as_ref()
                {
                    continue;
                }
                if let Some(class) = &needs_class
                    && self.has_class(class) != Some(true)
                {
                    continue;
                }
                if !self.is_tag_closer() || visit_closers {
                    return true;
                }
            }
            return false;
        };
        let mut match_offset = query.match_offset.unwrap_or(1);
        while match_offset > 0 && self.next_token() {
            if self.get_token_type().as_deref() != Some(b"#tag") || self.is_tag_closer() {
                continue;
            }
            if let Some(class) = &needs_class
                && self.has_class(class) != Some(true)
            {
                continue;
            }
            if self.matches_breadcrumbs(breadcrumbs) {
                match_offset -= 1;
                if match_offset == 0 {
                    return true;
                }
            }
        }
        false
    }

    pub fn next_token(&mut self) -> bool {
        self.next_visitable_token()
    }

    fn next_visitable_token(&mut self) -> bool {
        loop {
            self.current_element = None;
            if self.last_error.is_some() {
                return false;
            }
            if self.element_queue.is_empty() {
                if self.step(ProcessNextNode) {
                    continue;
                }
                if self.last_error.is_some() {
                    return false;
                }
            }
            self.current_element = self.element_queue.pop_front();
            let Some(event) = self.current_element.clone() else {
                while self.stack_pop() {}
                if self.element_queue.is_empty() {
                    return false;
                }
                continue;
            };
            let is_pop = event.operation == Operation::Pop;
            if event.token.bookmark_name.as_deref() == Some(b"root-node") {
                continue;
            }
            if is_pop {
                self.breadcrumbs.pop();
            } else {
                self.breadcrumbs.push(event.token.node_name.clone());
            }
            if is_pop && self.expects_closer(Some(&event.token)) != Some(true) {
                continue;
            }
            return true;
        }
    }

    pub fn is_tag_closer(&self) -> bool {
        if self.is_virtual() {
            self.current_element
                .as_ref()
                .is_some_and(|e| e.operation == Operation::Pop)
                && self.get_token_type().as_deref() == Some(b"#tag")
        } else {
            self.tp.is_tag_closer()
        }
    }

    fn is_virtual(&self) -> bool {
        self.current_element
            .as_ref()
            .is_some_and(|e| e.provenance == Provenance::Virtual)
    }

    /// WP_HTML_Processor::matches_breadcrumbs
    pub fn matches_breadcrumbs(&self, breadcrumbs: &[Vec<u8>]) -> bool {
        let Some(last) = breadcrumbs.last() else {
            return true;
        };
        if last != b"*" && self.get_tag() != Some(last.to_ascii_uppercase()) {
            return false;
        }
        let mut pointer = breadcrumbs.len() - 1;
        for node in self.breadcrumbs.iter().rev() {
            let crumb = breadcrumbs[pointer].to_ascii_uppercase();
            if crumb != b"*" && *node != crumb {
                return false;
            }
            if pointer == 0 {
                return true;
            }
            pointer -= 1;
        }
        false
    }

    /// WP_HTML_Processor::expects_closer. `None` for `$node` reads the current token.
    pub fn expects_closer(&self, node: Option<&Token>) -> Option<bool> {
        let token_name = match node {
            Some(node) => node.node_name.clone(),
            None => self.get_token_name()?,
        };
        let namespace = node.map_or_else(|| self.get_namespace(), Token::namespace);
        let has_self_closing =
            node.map_or_else(|| self.has_self_closing_flag(), |n| n.has_self_closing_flag);
        Some(
            !(token_name.first() == Some(&b'#')
                || token_name == b"html"
                || (namespace == "html" && Self::is_void(&token_name))
                || (namespace == "html"
                    && matches!(
                        &token_name[..],
                        b"IFRAME"
                            | b"NOEMBED"
                            | b"NOFRAMES"
                            | b"SCRIPT"
                            | b"STYLE"
                            | b"TEXTAREA"
                            | b"TITLE"
                            | b"XMP"
                    ))
                || (namespace != "html" && has_self_closing)),
        )
    }

    /// WP_HTML_Processor::step. Returns false at the end of input, on
    /// incomplete input, or after an error (see [`Processor::get_last_error`]).
    pub fn step(&mut self, mut node_to_process: NodeToProcess) -> bool {
        // Iterative trampoline avoids unbounded call-stack recursion when many
        // consecutive tokens are ignored or reprocessed (e.g. `"<tr>".repeat(20_000)`).
        loop {
            self.pending_step = None;
            // Both halts (an unsupported markup error and an exhausted bookmark
            // budget) are caught by step() in PHP and read as `false`.
            let res = self.step_inner(node_to_process).unwrap_or_default();
            if let Some(next) = self.pending_step.take() {
                node_to_process = next;
                continue;
            }
            return res;
        }
    }

    fn step_inner(&mut self, node_to_process: NodeToProcess) -> Step {
        if self.last_error.is_some() {
            return Ok(false);
        }
        if node_to_process != ReprocessCurrentNode {
            let top_node = self.state.open.current_node();
            if let Some(top) = top_node
                && self.expects_closer(Some(&top)) != Some(true)
            {
                self.stack_pop();
            }
        }
        if node_to_process == ProcessNextNode {
            self.tp.next_token();
            if self.tp.parser_state() == ParserState::TextNode {
                self.tp.subdivide_text_appropriately();
            }
        }
        if matches!(
            self.tp.parser_state(),
            ParserState::IncompleteInput | ParserState::Complete
        ) {
            return Ok(false);
        }
        let adjusted_current_node = self.get_adjusted_current_node();
        let is_closer = self.is_tag_closer();
        let is_start_tag = self.tp.parser_state() == ParserState::MatchedTag && !is_closer;
        let token_name = self.get_token_name().unwrap_or_default();
        if node_to_process != ReprocessCurrentNode {
            let bookmark_name = self.bookmark_token()?;
            self.state.current_token = Some(Token::new(
                Some(&bookmark_name),
                &token_name,
                self.has_self_closing_flag(),
                Some(self.release_queue.clone()),
            ));
        }
        let parse_in_current_insertion_mode = self.state.open.count() == 0
            || adjusted_current_node.as_ref().is_some_and(|node| {
                node.namespace() == "html"
                    || (node.integration_node_type() == Some("math")
                        && ((is_start_tag
                            && !matches!(&token_name[..], b"MGLYPH" | b"MALIGNMARK"))
                            || token_name == b"#text"))
                    || (node.namespace() == "math"
                        && node.node_name == b"ANNOTATION-XML"
                        && is_start_tag
                        && token_name == b"SVG")
                    || (node.integration_node_type() == Some("html")
                        && (is_start_tag || token_name == b"#text"))
            });
        if !parse_in_current_insertion_mode {
            return self.step_in_foreign_content();
        }
        match self.state.insertion_mode {
            InsertionMode::Initial => self.step_initial(),
            InsertionMode::BeforeHtml => self.step_before_html(),
            InsertionMode::BeforeHead => self.step_before_head(),
            InsertionMode::InHead => self.step_in_head(),
            InsertionMode::InHeadNoscript => self.step_in_head_noscript(),
            InsertionMode::AfterHead => self.step_after_head(),
            InsertionMode::InBody => self.step_in_body(),
            InsertionMode::InTable => self.step_in_table(),
            InsertionMode::InTableText => self.step_in_table_text(),
            InsertionMode::InCaption => self.step_in_caption(),
            InsertionMode::InColumnGroup => self.step_in_column_group(),
            InsertionMode::InTableBody => self.step_in_table_body(),
            InsertionMode::InRow => self.step_in_row(),
            InsertionMode::InCell => self.step_in_cell(),
            InsertionMode::InTemplate => self.step_in_template(),
            InsertionMode::AfterBody => self.step_after_body(),
            InsertionMode::InFrameset => self.step_in_frameset(),
            InsertionMode::AfterFrameset => self.step_after_frameset(),
            InsertionMode::AfterAfterBody => self.step_after_after_body(),
            InsertionMode::AfterAfterFrameset => self.step_after_after_frameset(),
            mode @ (InsertionMode::InSelect | InsertionMode::InSelectInTable) => self.bail(
                &format!("Unaware of the requested parsing mode: '{}'.", mode.name()),
            ),
        }
    }

    /// `step()` as the insertion-mode methods call it: defers to the iterative
    /// trampoline in [`Self::step`] so arbitrarily many ignored/reprocessed
    /// tokens execute in O(1) stack space.
    fn next_step(&mut self, node_to_process: NodeToProcess) -> Step {
        self.pending_step = Some(node_to_process);
        Ok(false)
    }

    pub fn get_breadcrumbs(&self) -> &[Vec<u8>] {
        &self.breadcrumbs
    }

    pub fn get_current_depth(&self) -> usize {
        self.breadcrumbs.len()
    }

    /// WP_HTML_Processor::normalize
    pub fn normalize(html: &[u8]) -> Option<Vec<u8>> {
        Self::normalize_with(html, &mut Vec::new())
    }

    /// [`Processor::normalize`], also returning the notices PHP would raise.
    pub fn normalize_with(html: &[u8], diagnostics: &mut Vec<Diagnostic>) -> Option<Vec<u8>> {
        let mut processor = Self::create_fragment(html, b"<body>", "UTF-8")?;
        let result = processor.serialize();
        diagnostics.append(&mut processor.tp.diagnostics);
        result
    }

    /// WP_HTML_Processor::serialize
    pub fn serialize(&mut self) -> Option<Vec<u8>> {
        if self.tp.parser_state() != ParserState::Ready {
            self.tp.diagnostics.push(Diagnostic {
                function: "WP_HTML_Processor::serialize",
                message: "An HTML Processor which has already started processing cannot serialize its contents. Serialize immediately after creating the instance.".into(),
            });
            return None;
        }
        let mut html = Vec::new();
        while self.next_token() {
            html.extend(self.serialize_token());
        }
        if let Some(error) = self.get_last_error() {
            self.tp.diagnostics.push(Diagnostic {
                function: "WP_HTML_Processor::serialize",
                message: format!("Cannot serialize HTML Processor with parsing error: {error}."),
            });
            return None;
        }
        Some(html)
    }

    /// WP_HTML_Processor::serialize_token
    pub fn serialize_token(&mut self) -> Vec<u8> {
        let mut html: Vec<u8> = Vec::new();
        let token_type = self.get_token_type();
        match token_type.as_deref() {
            Some(b"#doctype") => {
                if let Some(doctype) = self.tp.get_doctype_info() {
                    html.extend_from_slice(b"<!DOCTYPE");
                    // `if ( $doctype->name )` is false for "" and "0".
                    if let Some(name) = &doctype.name
                        && !name.is_empty()
                        && name != b"0"
                    {
                        html.push(b' ');
                        html.extend_from_slice(name);
                    }
                    if let Some(public) = &doctype.public_identifier {
                        let quote = if public.contains(&b'"') { b'\'' } else { b'"' };
                        html.extend_from_slice(b" PUBLIC ");
                        html.push(quote);
                        html.extend_from_slice(public);
                        html.push(quote);
                    }
                    if let Some(system) = &doctype.system_identifier {
                        if doctype.public_identifier.is_none() {
                            html.extend_from_slice(b" SYSTEM");
                        }
                        let quote = if system.contains(&b'"') { b'\'' } else { b'"' };
                        html.push(b' ');
                        html.push(quote);
                        html.extend_from_slice(system);
                        html.push(quote);
                    }
                    html.push(b'>');
                }
            }
            Some(b"#text") => html.extend(Self::escape_text_for_serialization(
                &self.get_modifiable_text(),
            )),
            Some(b"#presumptuous-tag") => {}
            Some(b"#funky-comment" | b"#comment") => {
                html.extend_from_slice(b"<!--");
                html.extend(self.tp.get_full_comment_text().unwrap_or_default());
                html.extend_from_slice(b"-->");
            }
            Some(b"#processing-instruction") => {
                html.extend_from_slice(b"<?");
                html.extend(self.get_tag().unwrap_or_default());
                html.push(b' ');
                html.extend(self.get_modifiable_text());
                html.extend_from_slice(b"?>");
            }
            Some(b"#cdata-section") => {
                html.extend_from_slice(b"<![CDATA[");
                html.extend(self.get_modifiable_text());
                html.extend_from_slice(b"]]>");
            }
            _ => {}
        }
        if token_type.as_deref() != Some(b"#tag") {
            return html;
        }
        let tag_name = self.get_tag().unwrap_or_default();
        let in_html = self.get_namespace() == "html";
        let qualified_name = if in_html {
            tag_name.to_ascii_lowercase()
        } else {
            self.get_qualified_tag_name().unwrap_or_default()
        };
        if self.is_tag_closer() {
            html.extend_from_slice(b"</");
            html.extend(&qualified_name);
            html.push(b'>');
            return html;
        }
        let Some(attribute_names) = self.get_attribute_names_with_prefix(b"") else {
            html.push(b'<');
            html.extend(&qualified_name);
            html.push(b'>');
            return html;
        };
        html.push(b'<');
        html.extend(&qualified_name);
        let mut previous_attribute_was_true = false;
        let mut seen: Vec<Vec<u8>> = Vec::new();
        for attribute_name in attribute_names {
            let qualified = self
                .get_qualified_attribute_name(&attribute_name)
                .unwrap_or_default();
            let qualified = String::from_utf8_lossy(&qualified)
                .into_owned()
                .into_bytes();
            let serialized: Vec<u8> = qualified
                .iter()
                .map(|&c| if c == b' ' { b':' } else { c })
                .collect();
            if seen.contains(&qualified) {
                continue;
            }
            seen.push(qualified);
            if previous_attribute_was_true && serialized.first() == Some(&b'=') {
                html.extend_from_slice(b"=\"\"");
            }
            html.push(b' ');
            html.extend(&serialized);
            let value = self.get_attribute(&attribute_name);
            if let Some(Attribute::Value(value)) = &value {
                html.extend_from_slice(b"=\"");
                html.extend(Self::escape_text_for_serialization(value));
                html.push(b'"');
            }
            previous_attribute_was_true = value == Some(Attribute::True);
        }
        if !in_html && self.has_self_closing_flag() {
            html.extend_from_slice(b" /");
        }
        html.push(b'>');
        if in_html && matches!(&tag_name[..], b"TEXTAREA" | b"PRE" | b"LISTING") {
            html.push(b'\n');
        }
        if in_html
            && matches!(
                &tag_name[..],
                b"IFRAME"
                    | b"NOEMBED"
                    | b"NOFRAMES"
                    | b"SCRIPT"
                    | b"STYLE"
                    | b"TEXTAREA"
                    | b"TITLE"
                    | b"XMP"
            )
        {
            let mut text = self.get_modifiable_text();
            if !matches!(
                &tag_name[..],
                b"IFRAME" | b"NOEMBED" | b"NOFRAMES" | b"SCRIPT" | b"STYLE" | b"XMP"
            ) {
                text = Self::escape_text_for_serialization(&text);
            }
            html.extend(text);
            html.extend_from_slice(b"</");
            html.extend(&qualified_name);
            html.push(b'>');
        }
        html
    }

    /// htmlspecialchars( ENT_QUOTES | ENT_SUBSTITUTE | ENT_HTML5 ), then "\r" and NUL.
    fn escape_text_for_serialization(text: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            let c = text[i];
            if c >= 0x80 {
                match php_utf8_char(&text[i..]) {
                    Ok(length) => {
                        out.extend_from_slice(&text[i..i + length]);
                        i += length;
                    }
                    // ENT_SUBSTITUTE: one U+FFFD per invalid sequence, advancing by
                    // however many bytes PHP's decoder consumed for the failure.
                    Err(length) => {
                        out.extend_from_slice("\u{fffd}".as_bytes());
                        i += length;
                    }
                }
                continue;
            }
            match c {
                b'&' => out.extend_from_slice(b"&amp;"),
                b'"' => out.extend_from_slice(b"&quot;"),
                b'\'' => out.extend_from_slice(b"&apos;"),
                b'<' => out.extend_from_slice(b"&lt;"),
                b'>' => out.extend_from_slice(b"&gt;"),
                b'\r' => out.extend_from_slice(b"&#xD;"),
                0 => out.extend_from_slice("\u{fffd}".as_bytes()),
                c => out.push(c),
            }
            i += 1;
        }
        out
    }

    // --- Token accessors that account for virtual nodes -------------------

    fn bookmark_token(&mut self) -> Result<Vec<u8>, Halt> {
        self.flush_released_bookmarks();
        self.bookmark_counter += 1;
        let name = self.bookmark_counter.to_string().into_bytes();
        if !self.tp.set_bookmark(&name) {
            self.last_error = Some(ERROR_EXCEEDED_MAX_BOOKMARKS);
            return Err(Halt::MaxBookmarks);
        }
        Ok(name)
    }

    pub fn get_namespace(&self) -> &'static str {
        match &self.current_element {
            Some(event) => event.token.namespace(),
            None => self.tp.get_namespace(),
        }
    }

    pub fn get_tag(&self) -> Option<Vec<u8>> {
        if self.last_error.is_some() {
            return None;
        }
        if self.is_virtual() {
            return self
                .current_element
                .as_ref()
                .map(|e| e.token.node_name.clone());
        }
        let tag_name = self.tp.get_tag();
        if tag_name.as_deref() == Some(b"IMAGE")
            && self.get_namespace() == "html"
            && self.get_token_type().as_deref() == Some(b"#tag")
        {
            return Some(b"IMG".to_vec());
        }
        tag_name
    }

    pub fn has_self_closing_flag(&self) -> bool {
        !self.is_virtual() && self.tp.has_self_closing_flag()
    }

    pub fn get_token_name(&self) -> Option<Vec<u8>> {
        if self.is_virtual() {
            return self
                .current_element
                .as_ref()
                .map(|e| e.token.node_name.clone());
        }
        if self.tp.parser_state() == ParserState::MatchedTag {
            return self.get_tag();
        }
        self.tp.get_token_name()
    }

    pub fn get_token_type(&self) -> Option<Vec<u8>> {
        if self.is_virtual() {
            let node_name = &self.current_element.as_ref()?.token.node_name;
            let first = *node_name.first()?;
            if first.is_ascii_uppercase() {
                return Some(b"#tag".to_vec());
            }
            if node_name == b"html" {
                return Some(b"#doctype".to_vec());
            }
            return Some(node_name.clone());
        }
        self.tp.get_token_type()
    }

    pub fn get_attribute(&mut self, name: &[u8]) -> Option<Attribute> {
        if self.is_virtual() {
            None
        } else {
            self.tp.get_attribute(name)
        }
    }

    pub fn set_attribute(&mut self, name: &[u8], value: AttributeValue) -> bool {
        !self.is_virtual() && self.tp.set_attribute(name, value)
    }

    pub fn remove_attribute(&mut self, name: &[u8]) -> bool {
        !self.is_virtual() && self.tp.remove_attribute(name)
    }

    pub fn get_attribute_names_with_prefix(&mut self, prefix: &[u8]) -> Option<Vec<Vec<u8>>> {
        if self.is_virtual() {
            None
        } else {
            self.tp.get_attribute_names_with_prefix(prefix)
        }
    }

    pub fn add_class(&mut self, class_name: &[u8]) -> bool {
        !self.is_virtual() && self.tp.add_class(class_name)
    }

    pub fn remove_class(&mut self, class_name: &[u8]) -> bool {
        !self.is_virtual() && self.tp.remove_class(class_name)
    }

    pub fn has_class(&mut self, wanted_class: &[u8]) -> Option<bool> {
        if self.is_virtual() {
            None
        } else {
            self.tp.has_class(wanted_class)
        }
    }

    pub fn class_list(&mut self) -> Option<Vec<Vec<u8>>> {
        if self.is_virtual() {
            None
        } else {
            Some(self.tp.class_list())
        }
    }

    pub fn get_modifiable_text(&self) -> Vec<u8> {
        if self.is_virtual() {
            Vec::new()
        } else {
            self.tp.get_modifiable_text()
        }
    }

    pub fn get_comment_type(&self) -> Option<CommentType> {
        if self.is_virtual() {
            None
        } else {
            self.tp.get_comment_type()
        }
    }

    /// Inherited from WP_HTML_Tag_Processor, using the overridden accessors.
    pub fn get_qualified_tag_name(&self) -> Option<Vec<u8>> {
        let tag = self.get_tag()?;
        Some(crate::qualified::qualified_tag_name(
            self.get_namespace(),
            &tag,
        ))
    }

    /// Inherited from WP_HTML_Tag_Processor, using the overridden accessors.
    pub fn get_qualified_attribute_name(&self, attribute_name: &[u8]) -> Option<Vec<u8>> {
        if self.tp.parser_state() != ParserState::MatchedTag {
            return None;
        }
        Some(crate::qualified::qualified_attribute_name(
            self.get_namespace(),
            attribute_name,
        ))
    }

    /// Inherited from WP_HTML_Tag_Processor.
    ///
    /// For a virtual node the overridden accessors apply: an empty modifiable
    /// text and no comment type, so only a funky comment yields (empty) text.
    pub fn get_full_comment_text(&self) -> Option<Vec<u8>> {
        if self.is_virtual() {
            return (self.tp.parser_state() == ParserState::FunkyComment).then(Vec::new);
        }
        self.tp.get_full_comment_text()
    }

    /// Inherited from WP_HTML_Tag_Processor.
    pub fn paused_at_incomplete_token(&self) -> bool {
        self.tp.paused_at_incomplete_token()
    }

    pub fn get_doctype_info(&self) -> Option<DoctypeInfo> {
        self.tp.get_doctype_info()
    }

    pub fn get_updated_html(&mut self) -> Vec<u8> {
        self.tp.get_updated_html()
    }

    /// `WP_Block::get_block_bindings_processor`'s `replace_rich_text( $rich_text, $inner_block_offsets = array() )`.
    pub fn replace_rich_text(&mut self, rich_text: &[u8], inner_block_offsets: &[usize]) -> bool {
        if self.is_tag_closer() || self.expects_closer(None) != Some(true) {
            return false;
        }
        let depth = self.get_current_depth();
        let tag_name = self.get_tag();
        self.set_bookmark(b"_wp_block_bindings");
        let Some((opener_start, opener_len)) = self.tp.bookmark_span(b"__wp_block_bindings") else {
            return false;
        };
        let start = opener_start + opener_len;
        while self.next_token() && self.get_current_depth() >= depth {}
        if !self.is_tag_closer() || tag_name != self.get_tag() {
            return false;
        }
        self.set_bookmark(b"_wp_block_bindings");
        let Some((mut end, _)) = self.tp.bookmark_span(b"__wp_block_bindings") else {
            return false;
        };
        for &inner_block_offset in inner_block_offsets {
            if inner_block_offset >= start && inner_block_offset < end {
                end = inner_block_offset;
                break;
            }
        }
        self.tp
            .replace_span_signed(start, end as isize - start as isize, rich_text);
        true
    }

    pub fn release_bookmark(&mut self, bookmark_name: &[u8]) -> bool {
        self.flush_released_bookmarks();
        let mut name = b"_".to_vec();
        name.extend_from_slice(bookmark_name);
        self.tp.release_bookmark(&name)
    }

    pub fn set_bookmark(&mut self, bookmark_name: &[u8]) -> bool {
        if self.is_virtual() {
            self.doing_it_wrong(
                "WP_HTML_Processor::set_bookmark",
                "Cannot set bookmarks on tokens that do no appear in the original HTML text.",
            );
            return false;
        }
        self.flush_released_bookmarks();
        let mut name = b"_".to_vec();
        name.extend_from_slice(bookmark_name);
        self.tp.set_bookmark(&name)
    }

    pub fn has_bookmark(&mut self, bookmark_name: &[u8]) -> bool {
        self.flush_released_bookmarks();
        let mut name = b"_".to_vec();
        name.extend_from_slice(bookmark_name);
        self.tp.has_bookmark(&name)
    }

    /// WP_HTML_Processor::seek
    pub fn seek(&mut self, bookmark_name: &[u8]) -> bool {
        self.flush_released_bookmarks();
        self.tp.get_updated_html();
        let mut actual_name = b"_".to_vec();
        actual_name.extend_from_slice(bookmark_name);
        let processor_started_at = match &self.state.current_token {
            Some(token) => token
                .bookmark_name
                .as_ref()
                .and_then(|b| self.tp.bookmark_span(b))
                .map_or(0, |(start, _)| start),
            None => 0,
        };
        let bookmark_starts_at = self.tp.bookmark_span(&actual_name).map(|(start, _)| start);
        let backward = !bookmark_starts_at.is_some_and(|at| at > processor_started_at);
        if backward {
            while let Some(item) = self.state.open.stack.last().cloned() {
                self.stack_remove_node(&item);
            }
            while let Some(item) = self.state.active.stack.last().cloned() {
                self.state.active.remove_node(&item);
            }
            self.state.frameset_ok = true;
            self.state.stack_of_template_insertion_modes.clear();
            self.state.head_element = None;
            self.state.form_element = None;
            self.state.current_token = None;
            self.current_element = None;
            self.element_queue.clear();
            if self.context_node.is_none() {
                self.tp.change_parsing_namespace("html");
                self.state.insertion_mode = InsertionMode::Initial;
                self.breadcrumbs.clear();
                self.tp.put_bookmark(b"initial", 0, 0);
                self.parent_seek(b"initial");
                self.tp.release_bookmark(b"initial");
            } else {
                self.stack_push(Token::new(Some(b"root-node"), b"HTML", false, None));
                let context = self.context_node.clone().expect("checked above");
                self.tp
                    .change_parsing_namespace(if context.integration_node_type().is_some() {
                        "html"
                    } else {
                        context.namespace()
                    });
                if context.node_name == b"TEMPLATE" {
                    self.state
                        .stack_of_template_insertion_modes
                        .push(InsertionMode::InTemplate);
                }
                self.reset_insertion_mode_appropriately();
                self.breadcrumbs.truncate(2);
                if let Some(name) = &context.bookmark_name {
                    self.parent_seek(name);
                }
            }
        }
        loop {
            // A missing current token or bookmark reads as null in PHP, and
            // `null === null` ends the search.
            let current_start = self
                .state
                .current_token
                .as_ref()
                .and_then(|t| t.bookmark_name.as_ref())
                .and_then(|b| self.tp.bookmark_span(b))
                .map(|(start, _)| start);
            if !self.is_virtual() && current_start == bookmark_starts_at {
                return true;
            }
            if !self.next_token() {
                return false;
            }
        }
    }

    /// `parent::seek()`: its final `$this->next_token()` is this class's.
    fn parent_seek(&mut self, name: &[u8]) -> bool {
        match self.tp.seek_prepare(name) {
            SeekPrep::Return(result) => result,
            SeekPrep::Advance => self.next_token(),
        }
    }

    // --- Stack of open elements with the processor's push/pop handlers ----

    /// WP_HTML_Open_Elements::push and the handler set in the constructor.
    fn stack_push(&mut self, token: Tok) {
        self.state.open.stack.push(token.clone());
        self.state.open.after_element_push(&token);
        let is_virtual = self.state.current_token.is_none() || self.is_tag_closer();
        let same_node = self
            .state
            .current_token
            .as_ref()
            .is_some_and(|c| token.node_name == c.node_name);
        let provenance = if !same_node || is_virtual {
            Provenance::Virtual
        } else {
            Provenance::Real
        };
        self.element_queue.push_back(StackEvent {
            token: token.clone(),
            operation: Operation::Push,
            provenance,
        });
        self.tp
            .change_parsing_namespace(if token.integration_node_type().is_some() {
                "html"
            } else {
                token.namespace()
            });
    }

    fn after_element_pop(&mut self, item: Tok) {
        self.state.open.after_element_pop(&item);
        let is_virtual = self.state.current_token.is_none() || !self.is_tag_closer();
        let same_node = self
            .state
            .current_token
            .as_ref()
            .is_some_and(|c| item.node_name == c.node_name);
        let provenance = if !same_node || is_virtual {
            Provenance::Virtual
        } else {
            Provenance::Real
        };
        self.element_queue.push_back(StackEvent {
            token: item,
            operation: Operation::Pop,
            provenance,
        });
        match self.get_adjusted_current_node() {
            Some(node) => {
                self.tp
                    .change_parsing_namespace(if node.integration_node_type().is_some() {
                        "html"
                    } else {
                        node.namespace()
                    });
            }
            None => {
                self.tp.change_parsing_namespace("html");
            }
        }
    }

    /// WP_HTML_Open_Elements::pop
    fn stack_pop(&mut self) -> bool {
        let Some(item) = self.state.open.stack.pop() else {
            return false;
        };
        self.after_element_pop(item);
        true
    }

    /// WP_HTML_Open_Elements::pop_until
    fn stack_pop_until(&mut self, html_tag_name: &[u8]) -> bool {
        while let Some(item) = self.state.open.stack.last().cloned() {
            self.stack_pop();
            if item.namespace() != "html" {
                continue;
            }
            if html_tag_name == H1_THROUGH_H6 && is_h1_to_h6(&item.node_name) {
                return true;
            }
            if html_tag_name == &item.node_name[..] {
                return true;
            }
        }
        false
    }

    /// WP_HTML_Open_Elements::remove_node: matches by bookmark name.
    fn stack_remove_node(&mut self, token: &Token) -> bool {
        let Some(position) = self
            .state
            .open
            .stack
            .iter()
            .rposition(|item| token.bookmark_name == item.bookmark_name)
        else {
            return false;
        };
        let item = self.state.open.stack.remove(position);
        self.after_element_pop(item);
        true
    }

    fn clear_to_table_context(&mut self) {
        while let Some(item) = self.state.open.stack.last().cloned() {
            if matches!(&item.node_name[..], b"TABLE" | b"TEMPLATE" | b"HTML") {
                break;
            }
            self.stack_pop();
        }
    }

    fn clear_to_table_body_context(&mut self) {
        while let Some(item) = self.state.open.stack.last().cloned() {
            if matches!(
                &item.node_name[..],
                b"TBODY" | b"TFOOT" | b"THEAD" | b"TEMPLATE" | b"HTML"
            ) {
                break;
            }
            self.stack_pop();
        }
    }

    fn clear_to_table_row_context(&mut self) {
        while let Some(item) = self.state.open.stack.last().cloned() {
            if matches!(&item.node_name[..], b"TR" | b"TEMPLATE" | b"HTML") {
                break;
            }
            self.stack_pop();
        }
    }

    /// The nodes of `walk_up( $above_this_node )`, nearest first.
    fn walk_up_above(&self, above: &Tok) -> Vec<Tok> {
        let stack = &self.state.open.stack;
        let mut found = false;
        let mut out = Vec::new();
        for node in stack.iter().rev() {
            if !found {
                found = Rc::ptr_eq(node, above);
                continue;
            }
            out.push(node.clone());
        }
        out
    }

    // --- Helpers shared by the insertion modes -----------------------------

    fn current_token(&self) -> Tok {
        self.state
            .current_token
            .clone()
            .expect("an insertion mode only runs with a current token")
    }

    /// `"{$op_sigil}{$token_name}"` and whether the token is a tag closer.
    fn op(&self) -> (Vec<u8>, bool) {
        let token_name = self.get_token_name().unwrap_or_default();
        let token_type = self.get_token_type();
        let is_closer = self.tp.is_tag_closer();
        let mut op = Vec::with_capacity(token_name.len() + 1);
        if token_type.as_deref() == Some(b"#tag") {
            op.push(if is_closer { b'-' } else { b'+' });
        }
        op.extend(token_name);
        (op, is_closer)
    }

    fn text_classification(&self) -> TextClassification {
        self.tp.text_node_classification()
    }

    fn close_a_p_element(&mut self) {
        self.generate_implied_end_tags(Some(b"P"));
        self.stack_pop_until(b"P");
    }

    fn generate_implied_end_tags(&mut self, except_for_this_element: Option<&[u8]>) {
        loop {
            if let Some(except) = except_for_this_element
                && self.state.open.current_node_is(except)
            {
                return;
            }
            let Some(current) = self.state.open.current_node() else {
                return;
            };
            if !matches!(
                &current.node_name[..],
                b"DD"
                    | b"DT"
                    | b"LI"
                    | b"OPTGROUP"
                    | b"OPTION"
                    | b"P"
                    | b"RB"
                    | b"RP"
                    | b"RT"
                    | b"RTC"
            ) {
                return;
            }
            self.stack_pop();
        }
    }

    fn generate_implied_end_tags_thoroughly(&mut self) {
        while let Some(current) = self.state.open.current_node() {
            if !matches!(
                &current.node_name[..],
                b"CAPTION"
                    | b"COLGROUP"
                    | b"DD"
                    | b"DT"
                    | b"LI"
                    | b"OPTGROUP"
                    | b"OPTION"
                    | b"P"
                    | b"RB"
                    | b"RP"
                    | b"RT"
                    | b"RTC"
                    | b"TBODY"
                    | b"TD"
                    | b"TFOOT"
                    | b"TH"
                    | b"THEAD"
                    | b"TR"
            ) {
                return;
            }
            self.stack_pop();
        }
    }

    fn get_adjusted_current_node(&self) -> Option<Tok> {
        if self.context_node.is_some() && self.state.open.count() == 1 {
            return self.context_node.clone();
        }
        self.state.open.current_node()
    }

    /// WP_HTML_Processor::reconstruct_active_formatting_elements: PHP only
    /// supports the case where nothing needs reconstructing.
    fn reconstruct_active_formatting_elements(&mut self) -> Result<bool, Halt> {
        if self.state.active.count() == 0 {
            return Ok(false);
        }
        let last_entry = self.state.active.current_node().expect("count checked");
        if last_entry.node_name == b"marker" || self.state.open.contains_node(&last_entry) {
            return Ok(false);
        }
        self.bail("Cannot reconstruct active formatting elements when advancing and rewinding is required.")
    }

    fn reset_insertion_mode_appropriately(&mut self) {
        let first_node = self.state.open.stack.first().cloned();
        let mut last = false;
        let nodes: Vec<Tok> = self.state.open.stack.iter().rev().cloned().collect();
        for mut node in nodes {
            if first_node.as_ref().is_some_and(|f| Rc::ptr_eq(f, &node)) {
                last = true;
                if let Some(context) = &self.context_node {
                    node = context.clone();
                }
            }
            if node.namespace() != "html" {
                continue;
            }
            use InsertionMode as M;
            match &node.node_name[..] {
                b"TD" | b"TH" if !last => {
                    self.state.insertion_mode = M::InCell;
                    return;
                }
                b"TR" => {
                    self.state.insertion_mode = M::InRow;
                    return;
                }
                b"TBODY" | b"THEAD" | b"TFOOT" => {
                    self.state.insertion_mode = M::InTableBody;
                    return;
                }
                b"CAPTION" => {
                    self.state.insertion_mode = M::InCaption;
                    return;
                }
                b"COLGROUP" => {
                    self.state.insertion_mode = M::InColumnGroup;
                    return;
                }
                b"TABLE" => {
                    self.state.insertion_mode = M::InTable;
                    return;
                }
                b"TEMPLATE" => {
                    // end() of an empty array is false, which PHP stores as the mode.
                    if let Some(mode) = self.state.stack_of_template_insertion_modes.last() {
                        self.state.insertion_mode = *mode;
                    }
                    return;
                }
                b"HEAD" if !last => {
                    self.state.insertion_mode = M::InHead;
                    return;
                }
                b"BODY" => {
                    self.state.insertion_mode = M::InBody;
                    return;
                }
                b"FRAMESET" => {
                    self.state.insertion_mode = M::InFrameset;
                    return;
                }
                b"HTML" => {
                    self.state.insertion_mode = if self.state.head_element.is_some() {
                        M::AfterHead
                    } else {
                        M::BeforeHead
                    };
                    return;
                }
                _ => {}
            }
        }
        self.state.insertion_mode = InsertionMode::InBody;
    }

    fn close_cell(&mut self) {
        self.generate_implied_end_tags(None);
        while let Some(element) = self.state.open.stack.last().cloned() {
            self.stack_pop();
            if element.node_name == b"TD" || element.node_name == b"TH" {
                break;
            }
        }
        self.state.active.clear_up_to_last_marker();
        self.state.insertion_mode = InsertionMode::InRow;
    }

    fn insert_html_element(&mut self, token: &Tok) {
        self.stack_push(token.clone());
    }

    fn insert_foreign_element(&mut self, token: &Tok, _only_add_to_element_stack: bool) {
        let adjusted = self.get_adjusted_current_node();
        token.set_namespace(adjusted.map_or("html", |node| node.namespace()));
        if self.is_mathml_integration_point() {
            token.set_integration_node_type(Some("math"));
        } else if self.is_html_integration_point() {
            token.set_integration_node_type(Some("html"));
        }
        self.insert_html_element(token);
    }

    fn insert_virtual_node(
        &mut self,
        token_name: &[u8],
        bookmark_name: Option<&[u8]>,
    ) -> Result<Tok, Halt> {
        let here = self
            .state
            .current_token
            .as_ref()
            .and_then(|t| t.bookmark_name.as_ref())
            .and_then(|b| self.tp.bookmark_span(b));
        let name = match bookmark_name {
            Some(name) => name.to_vec(),
            None => self.bookmark_token()?,
        };
        self.tp
            .put_bookmark(&name, here.map_or(0, |(start, _)| start), 0);
        let token = Token::new(Some(&name), token_name, false, None);
        self.insert_html_element(&token);
        Ok(token)
    }

    fn is_mathml_integration_point(&self) -> bool {
        let Some(current) = &self.state.current_token else {
            return false;
        };
        if current.namespace() != "math" || current.node_name.first() != Some(&b'M') {
            return false;
        }
        matches!(
            &current.node_name[..],
            b"MI" | b"MO" | b"MN" | b"MS" | b"MTEXT"
        )
    }

    fn is_html_integration_point(&mut self) -> bool {
        let Some(current) = self.state.current_token.clone() else {
            return false;
        };
        if current.namespace() == "html" {
            return false;
        }
        if current.namespace() == "svg" {
            return matches!(
                &current.node_name[..],
                b"DESC" | b"FOREIGNOBJECT" | b"TITLE"
            );
        }
        if current.namespace() == "math" {
            if current.node_name != b"ANNOTATION-XML" {
                return false;
            }
            return match self.get_attribute(b"encoding") {
                Some(Attribute::Value(encoding)) => {
                    encoding.eq_ignore_ascii_case(b"application/xhtml+xml")
                        || encoding.eq_ignore_ascii_case(b"text/html")
                }
                _ => false,
            };
        }
        false
    }

    /// WP_HTML_Processor::is_special for a tag name.
    pub fn is_special(tag_name: &[u8]) -> bool {
        Self::is_special_namespaced(&tag_name.to_ascii_uppercase())
    }

    /// WP_HTML_Processor::is_special for a token.
    pub fn is_special_token(token: &Token) -> bool {
        if token.namespace() == "html" {
            Self::is_special_namespaced(&token.node_name.to_ascii_uppercase())
        } else {
            let mut name = token.namespace().as_bytes().to_vec();
            name.push(b' ');
            name.extend_from_slice(&token.node_name);
            Self::is_special_namespaced(&name)
        }
    }

    fn is_special_namespaced(tag_name: &[u8]) -> bool {
        matches!(
            tag_name,
            b"ADDRESS"
                | b"APPLET"
                | b"AREA"
                | b"ARTICLE"
                | b"ASIDE"
                | b"BASE"
                | b"BASEFONT"
                | b"BGSOUND"
                | b"BLOCKQUOTE"
                | b"BODY"
                | b"BR"
                | b"BUTTON"
                | b"CAPTION"
                | b"CENTER"
                | b"COL"
                | b"COLGROUP"
                | b"DD"
                | b"DETAILS"
                | b"DIR"
                | b"DIV"
                | b"DL"
                | b"DT"
                | b"EMBED"
                | b"FIELDSET"
                | b"FIGCAPTION"
                | b"FIGURE"
                | b"FOOTER"
                | b"FORM"
                | b"FRAME"
                | b"FRAMESET"
                | b"H1"
                | b"H2"
                | b"H3"
                | b"H4"
                | b"H5"
                | b"H6"
                | b"HEAD"
                | b"HEADER"
                | b"HGROUP"
                | b"HR"
                | b"HTML"
                | b"IFRAME"
                | b"IMG"
                | b"INPUT"
                | b"KEYGEN"
                | b"LI"
                | b"LINK"
                | b"LISTING"
                | b"MAIN"
                | b"MARQUEE"
                | b"MENU"
                | b"META"
                | b"NAV"
                | b"NOEMBED"
                | b"NOFRAMES"
                | b"NOSCRIPT"
                | b"OBJECT"
                | b"OL"
                | b"P"
                | b"PARAM"
                | b"PLAINTEXT"
                | b"PRE"
                | b"SCRIPT"
                | b"SEARCH"
                | b"SECTION"
                | b"SELECT"
                | b"SOURCE"
                | b"STYLE"
                | b"SUMMARY"
                | b"TABLE"
                | b"TBODY"
                | b"TD"
                | b"TEMPLATE"
                | b"TEXTAREA"
                | b"TFOOT"
                | b"TH"
                | b"THEAD"
                | b"TITLE"
                | b"TR"
                | b"TRACK"
                | b"UL"
                | b"WBR"
                | b"XMP"
                | b"math MI"
                | b"math MO"
                | b"math MN"
                | b"math MS"
                | b"math MTEXT"
                | b"math ANNOTATION-XML"
                | b"svg DESC"
                | b"svg FOREIGNOBJECT"
                | b"svg TITLE"
        )
    }

    /// WP_HTML_Processor::is_void
    pub fn is_void(tag_name: &[u8]) -> bool {
        matches!(
            &tag_name.to_ascii_uppercase()[..],
            b"AREA"
                | b"BASE"
                | b"BASEFONT"
                | b"BGSOUND"
                | b"BR"
                | b"COL"
                | b"EMBED"
                | b"FRAME"
                | b"HR"
                | b"IMG"
                | b"INPUT"
                | b"KEYGEN"
                | b"LINK"
                | b"META"
                | b"PARAM"
                | b"SOURCE"
                | b"TRACK"
                | b"WBR"
        )
    }

    /// WP_HTML_Processor::get_encoding
    pub fn get_encoding(label: &[u8]) -> Option<&'static str> {
        match &strip_ws(label).to_ascii_lowercase()[..] {
            b"unicode-1-1-utf-8" | b"unicode11utf8" | b"unicode20utf8" | b"utf-8" | b"utf8"
            | b"x-unicode20utf8" => Some("UTF-8"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fragment(html: &str) -> Processor {
        Processor::create_fragment(html, b"<body>", "UTF-8").unwrap()
    }

    #[test]
    fn breadcrumbs_and_virtual_nodes() {
        let mut p = fragment("<table><td>x</td></table>");
        let mut seen = Vec::new();
        while p.next_token() {
            let crumbs: Vec<String> = p
                .get_breadcrumbs()
                .iter()
                .map(|c| String::from_utf8_lossy(c).into_owned())
                .collect();
            seen.push((p.get_token_name().unwrap(), crumbs.join(">")));
        }
        let names: Vec<&[u8]> = seen.iter().map(|(n, _)| n.as_slice()).collect();
        assert_eq!(
            names,
            [
                &b"TABLE"[..],
                b"TBODY",
                b"TR",
                b"TD",
                b"#text",
                b"TD",
                b"TR",
                b"TBODY",
                b"TABLE"
            ]
        );
        assert_eq!(seen[3].1, "HTML>BODY>TABLE>TBODY>TR>TD");
        assert_eq!(p.get_last_error(), None);
    }

    #[test]
    fn normalizes_and_reports_unsupported_markup() {
        assert_eq!(
            Processor::normalize(b"<P CLASS=a>x<br></P>").unwrap(),
            b"<p class=\"a\">x<br></p>"
        );
        let mut p = fragment("<form><div></form>");
        while p.next_token() {}
        assert_eq!(p.get_last_error(), Some(ERROR_UNSUPPORTED));
        assert!(p.get_unsupported_exception().is_some());
    }

    #[test]
    fn seeks_back_to_a_bookmark() {
        let mut p = fragment("<div><p>a</p></div>");
        assert!(p.next_tag(None));
        assert!(p.next_tag(None));
        assert!(p.set_bookmark(b"p"));
        while p.next_token() {}
        assert!(p.seek(b"p"));
        assert_eq!(p.get_tag().unwrap(), b"P");
        assert_eq!(p.get_current_depth(), 4);
    }

    #[test]
    fn static_helpers() {
        assert!(Processor::is_special(b"div"));
        assert!(!Processor::is_special(b"span"));
        assert!(Processor::is_void(b"BR"));
        assert_eq!(Processor::get_encoding(b" UTF8\n"), Some("UTF-8"));
    }

    #[test]
    fn deeply_repeated_table_rows_do_not_overflow_stack() {
        let html = "<table>".to_string() + &"<tr>".repeat(10_000) + "</table>";
        let mut p = fragment(&html);
        let mut count = 0usize;
        while p.next_token() {
            count += 1;
        }
        assert!(count > 10_000);
    }
}
