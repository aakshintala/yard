//! `yard work edit`: the flags as one channel edit, and what it prints. Who
//! may make it is the store's rule (`store/work_edit.rs`).
//!
//! Edit it for: A change to what `yard work edit` takes or prints.

use super::*;
use crate::store::WorkEdit;

/// `command` is a [`WorkCommand::Edit`].
pub(super) fn edit(command: &WorkCommand, store: &Store) -> Result<Output, CliError> {
    let WorkCommand::Edit {
        slug,
        name,
        scope,
        by,
    } = command
    else {
        unreachable!("matched in execute_store_on")
    };
    let edit = WorkEdit {
        name: name.clone(),
        scope: scope.clone(),
    };
    let edited = store.edit_work(slug, &edit, named(by)?)?;
    let text = edited.text();
    Output::new(edited.work, text)
}
