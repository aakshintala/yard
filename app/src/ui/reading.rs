//! Shared UI reading implementation.

use super::*;

/// Runs `work` off the UI thread and lands what it gives with `done`. Returns false when it
/// could not start (a `--snap` run, or no thread to run on), and then nothing lands. A read in it
/// answered 401 `sign_in` opens the sign-in sheet (`signin::read_refused`).
pub(super) fn run<T: Send + 'static>(
    st: &mut State,
    work: impl FnOnce(&dyn Fetch) -> T + Send + 'static,
    done: impl FnOnce(&mut State, T, &mut Tx) + Send + 'static,
) -> bool {
    let Some(handle) = st.handle.clone() else {
        return false;
    };
    let fetch = Arc::clone(&st.fetch);
    let life = Arc::downgrade(&st.write_life);
    let waiting = handle.clone();
    let signed = signin::signed(st);
    rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let pause = move |delay| {
            if life.strong_count() == 0 {
                return false;
            }
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::sleep(delay);
            #[cfg(target_arch = "wasm32")]
            let _ = delay;
            life.strong_count() != 0 && !cfg!(target_arch = "wasm32")
        };
        let changed = move |active| {
            waiting.update(move |st, _| {
                if active {
                    st.updating += 1;
                } else {
                    st.updating = st.updating.saturating_sub(1);
                }
            });
        };
        let answer = {
            let updating = crate::client::updating::Waiting::new(&watch, &pause, &changed);
            work(&updating)
        };
        let refused = watch.refused();
        handle.update(move |st, tx| {
            done(st, answer, tx);
            if refused {
                signin::read_refused(st, signed);
            }
            #[cfg(test)]
            {
                st.ran += 1;
            }
        });
        #[cfg(test)]
        posted::bump();
    })
    .is_ok()
}

/// Makes a read off the UI thread with `get`, given the origin, and lands the answer with
/// `done`, unless another read has started since. A 401 `sign_in` opens the sign-in sheet, as
/// it does for a write (`signin::read_refused`).
pub(super) fn read<T: Send + 'static>(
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
    let signed = signin::signed(st);
    let spawned = rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let answer = get(&watch, &work_origin);
        let refused = watch.refused();
        handle.update(move |st, _| {
            #[cfg(test)]
            {
                st.landed += 1;
            }
            // A read another has superseded lands nothing and asks nothing.
            if st.attempt == attempt {
                done(st, work_origin, answer);
                if refused {
                    signin::read_refused(st, signed);
                }
            }
        });
        #[cfg(test)]
        posted::bump();
    });
    if spawned.is_err() {
        done(st, origin, Err(ReadError::NoAnswer));
    }
}

/// Makes one more read of the pass `read` started (the attempt now), off the UI thread, and
/// lands it with `done` (`None` when it failed) unless a newer pass has started: the parts of
/// one pass go at once and each lands on its own (t-1189).
pub(super) fn part<T: Send + 'static>(
    st: &mut State,
    origin: String,
    get: impl FnOnce(&dyn Fetch, &str) -> Result<T, ReadError> + Send + 'static,
    done: fn(&mut State, Option<T>),
) {
    let attempt = st.attempt;
    let Some(handle) = st.handle.clone() else {
        return done(st, None);
    };
    let fetch = Arc::clone(&st.fetch);
    let signed = signin::signed(st);
    let spawned = rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let answer = get(&watch, &origin).ok();
        let refused = watch.refused();
        handle.update(move |st, _| {
            if st.attempt == attempt {
                done(st, answer);
                if refused {
                    signin::read_refused(st, signed);
                }
            }
        });
        #[cfg(test)]
        posted::bump();
    });
    if spawned.is_err() {
        done(st, None);
    }
}
