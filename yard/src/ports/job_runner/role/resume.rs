//! Resume stays on the original remote session route. Local account migration
//! retains its existing copied-conversation path; it is not a remote move.

use super::*;

impl RoleRouter {
    pub(super) fn resume_on_route(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        let destination = self.at(key)?;
        let previous = self.at(&from.0)?;
        let remote = |place: &Place<'_>| match place {
            Place::Home(_) => None,
            Place::Role(role) => role.remote.as_ref().map(|saved| saved.route.clone()),
        };
        let old = remote(&previous);
        let new = remote(&destination);
        if old.is_some() || new.is_some() {
            let same = old.zip(new).is_some_and(|(a, b)| {
                a.host == b.host
                    && a.role == b.role
                    && a.account == b.account
                    && a.runner == b.runner
                    && a.uid == b.uid
                    && a.mapping_revision == b.mapping_revision
                    && a.generation == b.generation
            });
            if !same {
                return Err(failed(
                    "cannot resume a role session on another route".into(),
                ));
            }
        }
        match destination {
            Place::Home(home) => home.resume(key, from, spec, prompt),
            Place::Role(role) => {
                let session = match previous {
                    Place::Home(home) => builtin::session(&home.state().join(&from.0)),
                    Place::Role(_) => None,
                };
                role.resume_as(key, from, session, spec, prompt)
            }
        }
    }
}
