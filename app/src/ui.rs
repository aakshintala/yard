//! The app's screens: the list of them, the stack of open ones, and the choice of which to draw.
//! Each screen is a file of its own under `src/ui/`.

use std::sync::Arc;

use rune::prefs::Prefs;
use rune::{App, AppHandle, AppSpec, Cx, El, col};
use rune_kit::Kit;

use crate::client::{Fetch, Http, ReadError};

/// The list of screens. Each line is `Variant: module`, where `src/ui/<module>.rs` holds
/// `pub struct Variant` and `pub fn view(&Variant, &Kit, back: bool) -> El`; `back` is true when a
/// screen is under it on the stack. A new screen adds one line here.
macro_rules! screens {
    ($($variant:ident: $module:ident),* $(,)?) => {
        $(pub mod $module;)*

        // The stack holds few screens; their size does not matter.
        #[allow(clippy::large_enum_variant)]
        pub enum Screen {
            $($variant($module::$variant),)*
        }

        fn draw(screen: &Screen, k: &Kit, back: bool) -> El {
            match screen {
                $(Screen::$variant(s) => $module::view(s, k, back),)*
            }
        }
    };
}

screens! {
    Field: field,
    Home: home,
    Stub: stub,
}

/// The app's identifier: where its settings are kept.
pub const APP_ID: &str = "dev.yard.app";
/// The settings key of the kept origin.
const ORIGIN: &str = "origin";

pub struct State {
    fetch: Arc<dyn Fetch>,
    prefs: Prefs,
    /// Lands the answer of a read made off the UI thread. `None` only in a `--snap` run.
    handle: Option<AppHandle<State>>,
    /// Bumped by every read; an answer to an older one changes nothing.
    attempt: u64,
    /// Reads whose answer has arrived, stale or not; lets a test wait for one.
    #[cfg(test)]
    pub landed: u32,
    /// The open screens, the one drawn last. Never empty.
    stack: Vec<Screen>,
}

impl State {
    /// The field when no origin is kept, else Home with the kept origin, unchecked.
    pub fn new(fetch: Arc<dyn Fetch>, prefs: Prefs, handle: Option<AppHandle<State>>) -> State {
        let screen = match prefs.get::<String>(ORIGIN) {
            Some(origin) => Screen::Home(home::Home::loading(origin)),
            None => Screen::Field(field::Field::new("")),
        };
        State {
            fetch,
            prefs,
            handle,
            attempt: 0,
            #[cfg(test)]
            landed: 0,
            stack: vec![screen],
        }
    }

    /// The origin kept from the last address that passed.
    pub fn kept(&self) -> Option<String> {
        self.prefs.get(ORIGIN)
    }

    /// The screen drawn.
    pub fn top(&self) -> &Screen {
        self.stack.last().expect("the stack is never empty")
    }

    pub fn top_mut(&mut self) -> &mut Screen {
        self.stack.last_mut().expect("the stack is never empty")
    }

    /// How many screens are open.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }
}

/// Opens `screen` over the one drawn; [`back`] returns to it.
pub fn push(st: &mut State, screen: Screen) {
    st.stack.push(screen);
}

/// Closes the screen drawn and returns to the one that opened it. Does nothing at the bottom.
pub fn back(st: &mut State) {
    if st.stack.len() > 1 {
        st.stack.pop();
    }
}

/// Closes every screen and opens `screen` alone, with nothing to go back to.
pub fn reset(st: &mut State, screen: Screen) {
    st.stack = vec![screen];
}

/// Makes a read off the UI thread with `get`, given the origin, and lands the answer with
/// `done`, unless another read has started since.
fn read<T: Send + 'static>(
    st: &mut State,
    origin: String,
    get: impl FnOnce(&dyn Fetch, &str) -> Result<T, ReadError> + Send + 'static,
    done: fn(&mut State, String, Result<T, ReadError>),
) {
    st.attempt += 1;
    let attempt = st.attempt;
    let Some(handle) = st.handle.clone() else {
        return;
    };
    let fetch = Arc::clone(&st.fetch);
    let work_origin = origin.clone();
    let spawned = rune::task::spawn("read", move || {
        let answer = get(&*fetch, &work_origin);
        handle.update(move |st, _| {
            #[cfg(test)]
            {
                st.landed += 1;
            }
            if st.attempt == attempt {
                done(st, work_origin, answer);
            }
        });
    });
    if spawned.is_err() {
        done(st, origin, Err(ReadError::NoAnswer));
    }
}

pub fn view(st: &State, cx: &mut Cx<State>) -> El {
    let k = Kit::neutral(cx.system_dark());
    let [top, right, bottom, left] = cx.safe_area();
    let body = col()
        .key("screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(k.c.bg_base)
        .child(draw(st.top(), &k, st.depth() > 1));
    rune_kit::root(body, Vec::new())
}

fn launch() -> State {
    State::new(Arc::new(Http::new()), Prefs::open(APP_ID), None)
}

/// The app, reading through `fetch` and keeping its origin in `prefs`.
pub fn app(fetch: Arc<dyn Fetch>, prefs: Prefs) -> App<State> {
    let spec = AppSpec::<State> {
        min_size: Some((320.0, 480.0)),
        ..AppSpec::new("Yard", (1100.0, 720.0), launch, view)
    };
    let app = App::new(spec);
    let handle = app.handle();
    let ready = handle.clone();
    app.init(move || State::new(fetch, prefs, Some(handle)))
        // A kept origin goes straight to Home, which reads once the first frame is up.
        .on_ready(move |_| ready.update(|st, _| home::refresh(st)))
}
