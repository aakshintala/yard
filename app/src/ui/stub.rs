//! A stub for a screen that is not built yet: its name, "Not built yet" and a way back
//! (D-344-1). A screen that opens one whose ticket has not merged pushes a stub in its place.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::Device;

pub struct Stub {
    /// The name of the screen it stands for.
    pub name: String,
    /// The thread it stands for, when it is one: on the Mac it opens in the rail.
    pub thread: Option<u64>,
}

impl Stub {
    pub fn new(name: impl Into<String>) -> Stub {
        Stub {
            name: name.into(),
            thread: None,
        }
    }

    /// A thread, by its id, named by its title.
    pub fn thread(id: u64, title: impl Into<String>) -> Stub {
        Stub {
            name: title.into(),
            thread: Some(id),
        }
    }
}

/// `back` is false at the bottom of the stack, where there is nothing to go back to.
pub fn view(stub: &Stub, k: &Kit, back: bool, _device: &Device) -> El {
    let mut bar = row().w_full().h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            Button::new("Back")
                .variant(ButtonVariant::Ghost)
                .on_press(super::back)
                .build(k)
                .key("back"),
        );
    }
    bar = bar.child(
        text(stub.name.clone())
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .truncate()
            .key("stub-name"),
    );
    col().key("stub").w_full().h_full().child(bar).child(
        col().w_full().px(16.0).pt(8.0).child(
            text("Not built yet")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        ),
    )
}
