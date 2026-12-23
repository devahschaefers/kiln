//! The message body editor: Markdown that shows its formatting as it is
//! written. The text stays plain Markdown (drafts, sending, the toolbar and
//! the `/` menu all read and write it); only how it is drawn changes.
//!
//! - `parse`: what each line and byte of the text is, from the same events
//!   sending uses (`util::mailhtml::compose_events`).
//! - `shown`: one line as drawn, with markers the caret isn't on left out,
//!   and the map between the drawn text and the source.
//! - `edit`: what Enter, Backspace, Tab and the word keys do, and undo.
//! - `layout`: lines shaped and stacked; offsets to points and back.
//! - `editor`: the state behind the text area, its keys, mouse and IME.
//! - `element`: drawing it.

mod edit;
mod editor;
mod element;
mod layout;
mod parse;
mod shown;
#[cfg(test)]
mod tests;

pub use editor::BodyEditor;
