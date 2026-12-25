//! HTML: the text a browser would show, by the tokenizer alone. No tree is built, so nesting
//! costs nothing.

use std::cell::RefCell;

use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    EndTag, StartTag, Tag, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};

use super::{Out, Unread};

/// The elements that stand inside a line, around which a word goes on.
const IN_A_WORD: [&str; 12] = [
    "a", "abbr", "b", "em", "font", "i", "mark", "span", "strong", "sub", "sup", "u",
];

struct Sink<'a> {
    state: RefCell<State<'a>>,
}

struct State<'a> {
    out: &'a mut Out,
    /// Inside a script or a style sheet.
    hidden: bool,
    failed: Result<(), Unread>,
}

impl State<'_> {
    fn tag(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name: &str = &tag.name;
        if !IN_A_WORD.contains(&name) && self.failed.is_ok() {
            self.failed = self.out.end_word();
        }
        let raw = match name {
            "script" => RawKind::ScriptData,
            "style" => RawKind::Rawtext,
            _ => return TokenSinkResult::Continue,
        };
        match tag.kind {
            StartTag => {
                self.hidden = true;
                TokenSinkResult::RawData(raw)
            }
            EndTag => {
                self.hidden = false;
                TokenSinkResult::Continue
            }
        }
    }
}

impl TokenSink for Sink<'_> {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut state = self.state.borrow_mut();
        match token {
            Token::CharacterTokens(text) if !state.hidden && state.failed.is_ok() => {
                state.failed = state.out.push(&text);
            }
            TagToken(tag) => return state.tag(&tag),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

pub(super) fn read(html: &str, out: &mut Out) -> Result<(), Unread> {
    let mut tendril = StrTendril::new();
    tendril.push_slice(html);
    let queue = BufferQueue::default();
    queue.push_back(tendril);
    let sink = Sink {
        state: RefCell::new(State {
            out,
            hidden: false,
            failed: Ok(()),
        }),
    };
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the tokenizer is fed the whole input at once and `end` flushes it; a feed that yields has nothing more to say"
    )]
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.state.borrow().failed
}
