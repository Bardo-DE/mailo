//! How deep markup nests, before anything builds a tree of it.
//!
//! The HTML parser and serializer under ammonia recurse with the nesting of the markup, so a
//! message of a hundred thousand `<div>`s would take the stack with it. The depth is read here
//! first, with html5ever's tokenizer (the parser ammonia's own tree builder sits on), which
//! builds no tree: it keeps a stack of open element names, the way the tree builder's stack of
//! open elements goes, and stops at the first start tag that passes the limit.
//!
//! The count is an estimate in the safe direction. An end tag closes the nearest open element
//! of its name and what is inside it, and an end tag with no match closes nothing, so a sender
//! cannot keep the count down with end tags the parser would ignore. The tokenizer reads text
//! the tree builder takes as raw (the inside of `<style>`, `<textarea>`) as markup, which only
//! raises the count.

use crate::{Error, Limit, Limits, Result};
use html5ever::TokenizerResult;
use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    TagKind, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use std::cell::{Cell, RefCell};

/// Elements with no content and no end tag.
const VOID: [&str; 16] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr", "keygen", "frame",
];

/// Refuse `html` that nests deeper than `limits.max_depth`.
pub(crate) fn check(html: &str, limits: &Limits) -> Result<()> {
    // Every level costs at least three bytes (`<a>`), and a table's implied body at most counts
    // twice: markup this short cannot be deeper than the limit.
    if html.len() / 3 + 4 <= limits.max_depth {
        return Ok(());
    }
    let mut tendril = StrTendril::new();
    tendril.push_slice(html);
    let queue = BufferQueue::default();
    queue.push_back(tendril);
    let tokenizer = Tokenizer::new(
        Sink {
            open: RefCell::new(Vec::new()),
            depth: Cell::new(0),
            max: limits.max_depth,
            exceeded: Cell::new(false),
        },
        TokenizerOpts::default(),
    );
    if let TokenizerResult::Done = tokenizer.feed(&queue) {
        tokenizer.end();
    }
    if tokenizer.sink.exceeded.get() {
        return Err(Error::limit(Limit::Depth));
    }
    Ok(())
}

struct Sink {
    /// The open elements, each with how much depth it adds.
    open: RefCell<Vec<(String, usize)>>,
    depth: Cell<usize>,
    max: usize,
    exceeded: Cell<bool>,
}

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let TagToken(tag) = token else {
            return TokenSinkResult::Continue;
        };
        let name: &str = &tag.name;
        let mut open = self.open.borrow_mut();
        match tag.kind {
            TagKind::StartTag => {
                if VOID.contains(&name) {
                    return TokenSinkResult::Continue;
                }
                // A table implies a body for its rows.
                let weight = if name == "table" { 2 } else { 1 };
                let depth = self.depth.get() + weight;
                if depth > self.max {
                    self.exceeded.set(true);
                    // Nothing after this is read: pause the tokenizer, which hands `feed` back.
                    return TokenSinkResult::Script(());
                }
                self.depth.set(depth);
                open.push((name.to_owned(), weight));
            }
            TagKind::EndTag => {
                if let Some(at) = open.iter().rposition(|(open, _)| open == name) {
                    let freed: usize = open.drain(at..).map(|(_, weight)| weight).sum();
                    self.depth.set(self.depth.get().saturating_sub(freed));
                }
            }
        }
        TokenSinkResult::Continue
    }
}
