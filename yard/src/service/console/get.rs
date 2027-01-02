//! The exhaustive GET dispatch. Every variant is measured by tests/cost.rs.
//! Edit for: adding or changing a console GET; add its handler and cost case together.

use super::*;

macro_rules! routes {
    ($($name:ident => $path:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub(super) enum Route { $($name),+ }
        impl Route {
            pub(super) const ALL: &'static [Self] = &[$(Self::$name),+];
            pub(super) fn name(self) -> &'static str {
                match self { $(Self::$name => $path),+ }
            }
        }
    };
}

routes! {
    Home => "/",
    WebSettings => "/settings",
    WebSettingsScript => "/settings.js",
    Association => "/.well-known/apple-app-site-association",
    Enrol => "/enrol",
    EnrolScript => "/enrol.js",
    OriginScript => "/origin.js",
    ViewerScript => "/viewer.js",
    LiveFileScript => "/live_file.js",
    LiveProbe => "/live_probe",
    System => "/api/system",
    Status => "/api/status",
    Settings => "/api/settings",
    Activity => "/api/activity",
    Tickets => "/api/tickets",
    Roles => "/api/roles",
    Skills => "/api/skills",
    SkillText => "/api/skills/{name}/text",
    Rounds => "/api/rounds",
    Reports => "/api/reports",
    Standing => "/api/reports/standing",
    NeedsYou => "/api/needs-you",
    Search => "/api/search",
    Inbox => "/api/inbox",
    Recent => "/api/recent",
    Topics => "/api/topics",
    GeneralShelf => "/api/general/shelf",
    Nav => "/api/nav",
    Pause => "/pause",
    PauseScript => "/pause.js",
    Origin => "/auth/origin",
    File => "/api/files/{id}",
    FileText => "/api/files/{id}/text",
    FileFigures => "/api/files/{id}/figures",
    Push => "/api/push",
    OwnerAvailability => "/api/owner-availability",
    SessionList => "/api/tickets/{id}/sessions",
    SessionEvents => "/api/sessions/{run}/events",
    SessionSearch => "/api/sessions/search",
    Ticket => "/api/tickets/{id}",
    Activations => "/api/roles/{name}/activations",
    WorkShelf => "/api/works/{slug}/shelf",
    Role => "/api/roles/{name}",
    DirectShelf => "/api/direct/{role}/shelf",
    Direct => "/api/direct/{role}",
    Picture => "/api/pictures/{name}",
    Pages => "/api/pages",
    Page => "/api/pages/{name}",
    Viewer => "/files/{id}",
    PostHistory => "/api/posts/{id}/history",
    PostPage => "/api/posts/{id}/page",
    Topic => "/api/topics/{id}",
}

impl Route {
    pub(super) fn of(path: &str) -> Option<Self> {
        // The inventory is the recognizer, not a second list beside it.
        Self::ALL.iter().copied().find(|route| {
            let mut actual = path.split('/');
            for part in route.name().split('/') {
                let Some(value) = actual.next() else {
                    return false;
                };
                if part.starts_with('{') && part.ends_with('}') {
                    if value.is_empty() {
                        return false;
                    }
                } else if value != part {
                    return false;
                }
            }
            actual.next().is_none()
        })
    }
}

impl Console {
    pub(super) fn get(&self, request: &Request<'_>) -> Answer {
        let (path, target) = (request.path, request.target);
        let api = path.starts_with("/api/");
        let Some(route) = Route::of(path) else {
            // Preserve the method refusals of write-only resources.
            if let Some(auth) = path.strip_prefix("/auth/") {
                return self.auth(auth, request);
            }
            if path == FILES_BLOCKED {
                return self.file_blocked(request.method, request.body);
            }
            if path == FILES {
                return self.files(request, None);
            }
            if push::routed(path) {
                return self.push(request, None);
            }
            let action = path
                .strip_prefix("/api/actions/")
                .is_some_and(|a| actions::ACTIONS.contains(&a));
            let write = writes::Target::of(path).filter(|write| {
                !matches!(
                    write,
                    writes::Target::Open
                        | writes::Target::Settings
                        | writes::Target::Shelve(_)
                        | writes::Target::ShelveDirect(_)
                )
            });
            if action || path == PICTURE || write.is_some() {
                let mut answer = Answer::error(405, api);
                answer.allow = Some(if action {
                    "POST"
                } else if path == PICTURE {
                    "POST, DELETE"
                } else {
                    match write {
                        Some(writes::Target::React(_)) => "POST, DELETE",
                        Some(writes::Target::ShelfItem(_)) => "DELETE",
                        _ => "POST",
                    }
                });
                return answer;
            }
            return Answer::error(404, path.starts_with("/api/"));
        };
        let turn = heavy::is(path).then(|| self.shared.heavy.turn());
        if turn.is_some() {
            timing::mark("turn");
        }
        match route {
            Route::Origin => self.auth("origin", request),
            Route::File | Route::FileText | Route::FileFigures => self.files(request, None),
            Route::Push => self.push(request, None),
            Route::OwnerAvailability => self.owner_availability(request, None),
            Route::Pages => self.pages(),
            Route::Page => self.page(path.strip_prefix(PAGES).unwrap_or_default()),
            Route::Home => Answer::asset("text/html; charset=utf-8", HOME),
            Route::WebSettings => Answer::asset(
                "text/html; charset=utf-8",
                include_str!("../../../console/settings.html"),
            ),
            Route::WebSettingsScript => Answer::asset(
                "text/javascript; charset=utf-8",
                include_str!("../../../console/settings.js"),
            ),
            Route::Association => self.app_site_association(),
            Route::Enrol => Answer::asset("text/html; charset=utf-8", ENROL),
            Route::EnrolScript => Answer::asset("text/javascript; charset=utf-8", ENROL_JS),
            Route::OriginScript => Answer::asset("text/javascript; charset=utf-8", ORIGIN_JS),
            Route::ViewerScript => Answer::asset("text/javascript; charset=utf-8", VIEWER_JS),
            Route::LiveFileScript => Answer::asset("text/javascript; charset=utf-8", LIVE_FILE_JS),
            Route::LiveProbe => files::live_probe(request.host),
            Route::Pause | Route::PauseScript => self.pause_page(request),
            Route::System => match self.system() {
                Ok(value) => {
                    timing::mark("totals");
                    Answer::json(200, &value)
                }
                Err(error) => {
                    eprintln!("yardd: console /api/system: {error}");
                    Answer::error(500, true)
                }
            },
            Route::Status => self.status(),
            Route::Settings => {
                let config = self.config.get();
                self.read("/api/settings", |store| {
                    settings::read(&config, store).map(Some)
                })
            }
            Route::Activity => {
                let query = target.split('#').next().unwrap_or("");
                let query = query.split_once('?').map_or("", |(_, query)| query);
                let all = query.split('&').any(|pair| pair == "all=1");
                self.read("/api/activity", |store| {
                    activity::list(store, all).map(Some)
                })
            }
            Route::Tickets => match tickets::Filter::parse(query_of(target)) {
                Some(filter) => self.read("/api/tickets", |store| tickets::list(store, filter)),
                None => Answer::error(400, true),
            },
            Route::Roles => {
                let config = self.config.get();
                let names = config.role_names();
                self.read("/api/roles", |store| roles::list(store, &names).map(Some))
            }
            Route::Skills => {
                let config = self.config.get();
                self.read("/api/skills", |store| {
                    settings::skills_read(&config, store).map(Some)
                })
            }
            Route::SkillText => {
                let name = path
                    .strip_prefix("/api/skills/")
                    .and_then(|rest| rest.strip_suffix("/text"))
                    .and_then(files::percent_decode);
                let config = self.config.get();
                match name.map(|name| settings::skill_text(&config, &name)) {
                    Some(Ok(Some(value))) => Answer::json(200, &value),
                    None | Some(Ok(None)) => Answer::error(404, true),
                    Some(Err(error)) => {
                        eprintln!("yardd: console /api/skills/{{name}}/text: {error}");
                        Answer::error(500, true)
                    }
                }
            }
            Route::Rounds => {
                let query = target.split('#').next().unwrap_or("");
                let query = query.split_once('?').map_or("", |(_, query)| query);
                match rounds::days(query) {
                    Some(days) => {
                        self.read("/api/rounds", |store| rounds::report(store, days).map(Some))
                    }
                    None => Answer::error(400, true),
                }
            }
            Route::Reports => {
                let query = query_of(target);
                let config = self.config.get();
                let repo = reports::chosen_repo(query, &config);
                match (reports::range_days(query), repo) {
                    (Some(days), Ok(repo)) => self.read("/api/reports", |store| {
                        reports::week(store, days, repo.as_deref(), &config).map(Some)
                    }),
                    _ => Answer::error(400, true),
                }
            }
            Route::Standing => {
                let config = self.config.get();
                let query = query_of(target);
                if query.is_empty() {
                    return self.read("/api/reports/standing", |store| {
                        reports::standing::list(store, &config).map(Some)
                    });
                }
                let repo = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("repo=").and_then(files::percent_decode));
                match repo {
                    Some(repo) => self.read("/api/reports/standing", |store| {
                        reports::standing::one(store, &config, &repo)
                    }),
                    None => Answer::error(404, true),
                }
            }
            Route::NeedsYou => {
                self.read("/api/needs-you", |store| topics::needs_you(store).map(Some))
            }
            Route::Search => {
                let config = self.config.get();
                let roles = config.role_names();
                let mut unknown = None;
                let answer = self.read("/api/search", |store| {
                    match topics::search::answer(store, &roles, query_of(target))? {
                        Ok(value) => Ok(Some(value)),
                        Err(name) => {
                            unknown = Some(name);
                            Ok(Some(Value::Null))
                        }
                    }
                });
                match unknown {
                    // 400 naming the parameter whose value it does not know.
                    Some(name) => Answer::json(400, &json!({ "ok": false, "error": name })),
                    None => answer,
                }
            }
            Route::Inbox => {
                let config = self.config.get();
                let roles = config.role_names();
                self.read("/api/inbox", |store| {
                    topics::inbox::inbox(store, &roles).map(Some)
                })
            }
            Route::Recent => match topics::Query::parse(query_of(target)) {
                Some(query) => {
                    let config = self.config.get();
                    let roles = config.role_names();
                    self.read("/api/recent", |store| {
                        topics::recent::recent(store, &roles, query.before).map(Some)
                    })
                }
                None => Answer::error(400, true),
            },
            Route::Topics => match topics::Query::parse(query_of(target)) {
                Some(query) => {
                    let config = self.config.get();
                    let roles = config.role_names();
                    self.read("/api/topics", |store| {
                        topics::list(store, &roles, &query).map(Some)
                    })
                }
                None => Answer::error(400, true),
            },
            Route::GeneralShelf => {
                self.read("/api/general/shelf", |store| shelf::channel(store, None))
            }
            Route::Nav => {
                let config = self.config.get();
                let roles = config.role_names();
                let jobs = config.job_roles();
                let paused = self.shared.lock().paused;
                let stalled = !paused
                    && (self.shared.tick)
                        .stalled(self.clock.monotonic(), config.service.tick_secs)
                        .is_some();
                self.read("/api/nav", |store| {
                    let mut nav = topics::nav(store, &roles, &jobs, paused)?;
                    // Paused, then stalled, then trouble (D-2603-2).
                    if paused {
                        nav["system"]["state"] = "paused".into();
                    } else if stalled {
                        nav["system"]["state"] = "stalled".into();
                    }
                    // Whether the app offers Pages (pages.md): asked here, so
                    // Home needs no read of its own for one row.
                    nav["pages"] = config.pages_on().into();
                    // Use the same routing snapshot as the post write, not merely role presence.
                    nav["triage"] = config.triage().into();
                    for (name, role) in nav["roles"].as_object_mut().into_iter().flatten() {
                        role["takes_activations"] = store.role_takes_activations(name).into();
                    }
                    Ok(Some(super::picks::nav(&config, nav)))
                })
            }
            Route::SessionList
            | Route::SessionEvents
            | Route::SessionSearch
            | Route::Ticket
            | Route::Activations
            | Route::WorkShelf
            | Route::Role
            | Route::DirectShelf
            | Route::Direct
            | Route::Picture
            | Route::Viewer
            | Route::PostHistory
            | Route::PostPage
            | Route::Topic => {
                if let Some(route) = sessions::Route::of(path) {
                    self.sessions(request, &route, query_of(target))
                } else if let Some(id) = path.strip_prefix("/api/tickets/") {
                    match id.parse::<TicketId>() {
                        Ok(id) => {
                            let models = &self.config.get().models;
                            self.read("/api/tickets/{id}", |store| tickets::one(store, models, id))
                        }
                        Err(_) => Answer::error(404, true),
                    }
                } else if let Some(name) = path
                    .strip_prefix("/api/roles/")
                    .and_then(|rest| rest.strip_suffix("/activations"))
                {
                    let config = self.config.get();
                    let names = config.role_names();
                    match rounds::days(query_of(target)) {
                        Some(days) => self.read("/api/roles/{name}/activations", |store| {
                            roles::activations(store, &names, name, days)
                        }),
                        None => Answer::error(400, true),
                    }
                } else if let Some(slug) = path
                    .strip_prefix("/api/works/")
                    .and_then(|rest| rest.strip_suffix("/shelf"))
                    .filter(|slug| !slug.is_empty() && !slug.contains('/'))
                {
                    self.read("/api/works/{slug}/shelf", |store| {
                        shelf::channel(store, Some(slug))
                    })
                } else if let Some(name) = path.strip_prefix("/api/roles/") {
                    let config = self.config.get();
                    let names = config.role_names();
                    let jobs = config.job_roles();
                    self.read("/api/roles/{name}", |store| {
                        roles::one(store, &names, &jobs, name)
                    })
                } else if let Some(role) = path
                    .strip_prefix("/api/direct/")
                    .and_then(|rest| rest.strip_suffix("/shelf"))
                    .filter(|role| !role.is_empty() && !role.contains('/'))
                {
                    let config = self.config.get();
                    let roles = config.role_names();
                    self.read("/api/direct/{role}/shelf", |store| {
                        shelf::direct(store, &roles, role)
                    })
                } else if let Some(role) = path.strip_prefix("/api/direct/") {
                    let config = self.config.get();
                    let roles = config.role_names();
                    let before = query_of(target).split('&').find_map(|pair| {
                        pair.strip_prefix("before=")
                            .map(|value| value.parse::<i64>())
                    });
                    match before.transpose() {
                        Ok(before) => self.read("/api/direct/{role}", |store| {
                            topics::direct(store, &roles, role, before)?
                                .map(|page| super::picks::direct(store, &config, page))
                                .transpose()
                        }),
                        Err(_) => Answer::error(400, true),
                    }
                } else if let Some(name) = path.strip_prefix(PICTURES) {
                    self.picture(request, name)
                } else if let Some(id) = path.strip_prefix(VIEWER) {
                    self.viewer(request, id)
                } else if let Some(id) = post_edits::history_id(path) {
                    self.read("/api/posts/{id}/history", |store| {
                        post_edits::history(store, id)
                    })
                } else if let Some(id) = post_page::page_id(path) {
                    let config = self.config.get();
                    self.read("/api/posts/{id}/page", |store| {
                        let on = crate::settings::in_force(&config, store)?.service.pages;
                        post_page::page(store, id, on)
                    })
                } else if let Some(id) = path.strip_prefix("/api/topics/") {
                    let config = self.config.get();
                    let roles = config.role_names();
                    match id.parse::<i64>() {
                        Ok(id) => self.read("/api/topics/{id}", |store| {
                            let query = query_of(target);
                            let pages = crate::settings::in_force(&config, store)?.service.pages;
                            let thread = topics::one(store, &roles, id)?
                                .map(|mut value| {
                                    post_page::offer(&mut value, pages);
                                    super::picks::thread(store, &config, value)
                                })
                                .transpose()?;
                            match thread {
                                // With `q`, the posts that match it (console-api.md, Search).
                                Some(value)
                                    if query.split('&').any(|pair| pair.starts_with("q=")) =>
                                {
                                    let words = topics::search::words_in(query);
                                    topics::search::with_matches(store, value, &words).map(Some)
                                }
                                value => Ok(value),
                            }
                        }),
                        Err(_) => Answer::error(404, true),
                    }
                } else {
                    Answer::error(404, api)
                }
            }
        }
    }
}
