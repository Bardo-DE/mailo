//! The links of a message's page, as its reader sees them.

use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use std::cell::RefCell;

/// One link: what its anchor says, runs of space collapsed, and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub text: String,
    pub href: String,
}

/// How many links of one message are judged. A message with more than this is a list of links
/// no banner could name; each is still judged when it is followed.
const MOST: usize = 2_000;

#[derive(Default)]
struct Collect {
    open: Option<Link>,
    links: Vec<Link>,
}

impl Collect {
    fn close(&mut self) {
        if let Some(mut link) = self.open.take()
            && self.links.len() < MOST
        {
            link.text = link.text.split_whitespace().collect::<Vec<_>>().join(" ");
            self.links.push(link);
        }
    }
}

struct Sink(RefCell<Collect>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut found = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) if &*tag.name == "a" => {
                found.close();
                if tag.kind == TagKind::StartTag {
                    found.open = tag
                        .attrs
                        .iter()
                        .find(|attr| &*attr.name.local == "href")
                        .map(|attr| Link {
                            text: String::new(),
                            href: attr.value.to_string(),
                        });
                }
            }
            Token::CharacterTokens(text) => {
                if let Some(link) = &mut found.open {
                    link.text.push_str(&text);
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// Every link of `html`, in order.
pub fn links_of(html: &str) -> Vec<Link> {
    let queue = BufferQueue::default();
    queue.push_back(StrTendril::from_slice(html));
    let tokenizer = Tokenizer::new(Sink(RefCell::default()), TokenizerOpts::default());
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the tokenizer is fed the whole input at once and `end` flushes it; a feed that yields has nothing more to say"
    )]
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    let mut found = tokenizer.sink.0.borrow_mut();
    found.close();
    std::mem::take(&mut found.links)
}
