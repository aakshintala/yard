//! The skills pack, end to end but for the socket: a local bare repository
//! is the pack, the round reads it, and a server answers `yard skill`.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::cli::skill::skill_command;
use crate::cli::{CliError, Command, Output, SkillCommand};
use crate::ports::clock::fake::FakeClock;
use crate::service::actor;
use crate::service::reload::tests::{live, server, write};
use crate::service::server::{Request, Response, Server};
use crate::skills::Pin;
use crate::testing::TempDir;
use crate::types::Timestamp;
use crate::values::pipeline::SkillUse;
use crate::values::runner::JobKind;

const ROLE: &str = "yard_role";
const LANE: &str = "yard_lane";

struct World {
    dir: TempDir,
    server: Server,
    clock: Arc<FakeClock>,
    refresher: Refresher,
    /// While set, a fetch finds no repository.
    down: Arc<AtomicBool>,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = crate::testing::command(crate::testing::git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

impl World {
    fn new(name: &str) -> World {
        let dir = TempDir::new("skills", name);
        let path = write(&dir, |text| {
            text + "\n[alerts]\nhost = \"switchyard\"\n\n[skills]\nrepo = \"example/skills\"\n"
        });
        let live = live(&path);
        let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
        let mut server = server(&live);
        server.clock = clock.clone();
        let store = Store::open_configured(&live.get(), clock.clone()).unwrap();
        for (identity, token) in [("role:surveyor", ROLE), ("lane:t-1", LANE)] {
            let new = crate::store::NewToken {
                identity: identity.to_string(),
                hash: actor::hash(token),
                scope: json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: Some(Timestamp(i64::MAX / 2)),
            };
            store.issue_token(&new, "admin").unwrap();
        }
        std::fs::create_dir_all(dir.join("work")).unwrap();
        git(&dir.join("work"), &["init", "-q", "-b", "trunk"]);
        git(&dir, &["init", "-q", "--bare", "-b", "trunk", "pack.git"]);
        let down = Arc::new(AtomicBool::new(false));
        let (origin, failing) = (dir.join("pack.git"), down.clone());
        let refresher = Refresher {
            config: live,
            clock: clock.clone(),
            source: Box::new(move |_, pack| {
                let origin = match failing.load(Ordering::SeqCst) {
                    true => origin.with_extension("gone"),
                    false => origin.clone(),
                };
                Ok((pack.git(), format!("file://{}", origin.display())))
            }),
        };
        World {
            dir,
            server,
            clock,
            refresher,
            down,
        }
    }

    fn file(&self, path: &str, text: &str) {
        let path = self.dir.join("work").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Commit the work tree to the pack's default branch.
    fn push(&self) -> String {
        let work = self.dir.join("work");
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "skills"]);
        git(&work, &["push", "-q", "../pack.git", "trunk"]);
        git(&work, &["rev-parse", "HEAD"])
    }

    fn ask(&self, token: &str, command: Command) -> Result<Output, String> {
        let request = Request {
            command,
            stdin: String::new(),
            token: Some(token.to_string()),
        };
        match self.server.answer_from(&request, actor::own_uid() + 1) {
            Response::Ok(output) => Ok(output),
            Response::Error(error) => Err(error.to_string()),
        }
    }

    fn list(&self, words: &[&str]) -> Output {
        let words = words.iter().map(|word| word.to_string()).collect();
        let command = SkillCommand::List { words };
        self.ask(ROLE, Command::Skill { command }).unwrap()
    }

    fn show(&self, name: &str, file: Option<&str>) -> Result<Output, String> {
        let command = SkillCommand::Show {
            name: name.to_string(),
            file: file.map(str::to_string),
            out: None,
        };
        self.ask(ROLE, Command::Skill { command })
    }

    fn save(&self, name: &str, out: &Path) -> Result<Output, CliError> {
        crate::cli::skill::save(name, out, &mut |command, _| {
            self.ask(ROLE, command).map_err(CliError::Service)
        })
    }

    fn alerts(&self) -> Vec<(String, String)> {
        let store =
            Store::open_configured(&self.refresher.config.get(), self.clock.clone()).unwrap();
        let posts = store.posts_after(0).unwrap();
        posts
            .into_iter()
            .filter(|post| post.kind == PostKind::Alert)
            .map(|post| (post.addressee, post.body))
            .collect()
    }
}

fn skill(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n# How\n")
}

#[test]
fn a_role_lists_searches_and_loads_the_skills_of_the_newest_version_read() {
    let world = World::new("reads");
    let body = skill("grilling", "Question a plan");
    world.file("README.md", "not a skill");
    world.file("grilling/SKILL.md", &body);
    world.file("grilling/scripts/ask.sh", "#!/bin/sh\n");
    world.file("grilling/big.txt", &"x".repeat(256 * 1024 + 1));
    world.file(
        "tables/SKILL.md",
        &skill("tables", "Lay out a TABLE of a plan"),
    );
    world.file("bare/notes.md", "no skill file");
    world.file("renamed/SKILL.md", &skill("other", "Wrong name"));
    world.file("secret.txt", "outside the folder");
    let work = world.dir.join("work");
    let script = work.join("grilling/scripts/ask.sh");
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("../secret.txt", work.join("grilling/link.txt")).unwrap();
    std::os::unix::fs::symlink("grilling", work.join("linked")).unwrap();
    let first = world.push();
    world.refresher.round();

    let size = body.len();
    assert_eq!(
        world.list(&[]).text,
        format!(
            "example/skills at version {first}\n\
             grilling\t{size} bytes\tQuestion a plan\n\
             tables\t67 bytes\tLay out a TABLE of a plan\n\
             problem: bare is left out: it has no SKILL.md\n\
             problem: linked is left out: it is a link, which is not followed\n\
             problem: renamed is left out: its SKILL.md names it \"other\""
        )
    );
    let found = world.list(&["PLAN", "table"]);
    assert_eq!(
        found.value["skills"],
        json!([{"name": "tables", "description": "Lay out a TABLE of a plan", "size": 67}])
    );

    assert_eq!(
        world.show("grilling", None).unwrap().text,
        format!(
            "{body}\ngrilling at version {first}\n\
             Other files (`yard skill show grilling --file <path>`):\n\
             - big.txt: not served, over 256 KB\n\
             - link.txt: not served, a link, which is not followed\n\
             - scripts/ask.sh, 10 bytes"
        )
    );
    let file = |path| world.show("grilling", Some(path));
    assert_eq!(file("scripts/ask.sh").unwrap().text, "#!/bin/sh\n");
    assert!(file("link.txt").unwrap_err().contains("not followed"));
    assert!(file("big.txt").unwrap_err().contains("over 256 KB"));
    assert!(file("../secret.txt").unwrap_err().contains("has no file"));
    let unknown = world.show("griling", None).unwrap_err();
    assert!(
        unknown.contains("the closest are: grilling, tables"),
        "{unknown}"
    );

    let out = world.dir.join("out");
    let saved = world.save("grilling", &out).unwrap();
    assert_eq!(saved.notes.len(), 2, "{:?}", saved.notes);
    assert_eq!(std::fs::read_to_string(out.join("SKILL.md")).unwrap(), body);
    let mode = |path: &str| out.join(path).metadata().unwrap().permissions().mode();
    assert_ne!(mode("scripts/ask.sh") & 0o100, 0);
    assert_eq!(mode("SKILL.md") & 0o111, 0);
    assert!(out.join("link.txt").symlink_metadata().is_err());
    let again = world.save("grilling", &out).unwrap_err().to_string();
    assert!(again.contains("exists: name a new directory"), "{again}");

    world.file("tables/SKILL.md", &skill("tables", "Changed"));
    let second = world.push();
    assert_eq!(world.list(&[]).value["version"], json!(first));
    world.refresher.round();
    let listed = world.list(&["changed"]);
    assert_eq!(listed.value["version"], json!(second));
    assert_eq!(listed.value["skills"][0]["name"], json!("tables"));
}

#[test]
fn a_skill_loaded_during_a_fetch_leaves_the_fetch_its_credential_helper() {
    let world = World::new("during");
    world.file("tables/SKILL.md", &skill("tables", "Tables"));
    world.push();
    world.refresher.round();
    let config = world.refresher.config.get();
    let pack = Pack::of(&config).unwrap();
    let wired = live_git(&config, Path::new("/opt/yard/yardd"), "trunk");
    let env = fetcher(wired, &pack, "token".to_string()).env().unwrap();
    let (_, file) = env
        .into_iter()
        .find(|(name, _)| *name == "GIT_CONFIG_GLOBAL")
        .unwrap();

    world.show("tables", None).unwrap();

    let held = std::fs::read_to_string(file.unwrap()).unwrap();
    assert!(held.contains("/opt/yard/yard' --config"), "{held}");
}

#[test]
fn a_skill_over_the_roles_output_cap_says_so_first_and_names_out() {
    let world = World::new("cap");
    let long = skill("long", "Long") + &"word ".repeat(2_000);
    world.file("long/SKILL.md", &long);
    world.push();
    world.refresher.round();

    let text = world.show("long", None).unwrap().text;
    let first = text.lines().next().unwrap();
    assert!(first.contains("your output is cut at 8000"), "{first}");
    assert!(
        first.contains("`yard skill show long --out <new dir>`"),
        "{first}"
    );
    assert!(text.contains(&long));
}

#[test]
fn a_failed_fetch_keeps_the_last_version_and_an_hour_of_them_alerts_once() {
    let world = World::new("fails");
    world.file("tables/SKILL.md", &skill("tables", "Tables"));
    let version = world.push();
    world.refresher.round();
    let minutes = |minutes: u64| world.clock.advance(Duration::from_secs(minutes * 60));

    world.down.store(true, Ordering::SeqCst);
    minutes(5);
    world.refresher.round();
    let listed = world.list(&[]);
    assert_eq!(listed.value["version"], json!(version));
    assert_eq!(listed.value["read_at"], json!(1_000_000));
    assert_eq!(listed.value["skills"][0]["name"], json!("tables"));
    assert!(
        listed
            .text
            .contains("The last read failed, so this is what was read at "),
        "{}",
        listed.text
    );

    minutes(59);
    world.refresher.round();
    assert_eq!(world.alerts(), []);
    minutes(1);
    world.refresher.round();
    minutes(60);
    world.refresher.round();
    let alerts = world.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(alerts[0].0, "switchyard");
    assert!(
        alerts[0]
            .1
            .contains(&format!("Roles still get version {version}.")),
        "{}",
        alerts[0].1
    );

    world.down.store(false, Ordering::SeqCst);
    world.refresher.round();
    assert_eq!(world.list(&[]).value["failing"], json!(null));
    world.down.store(true, Ordering::SeqCst);
    world.refresher.round();
    minutes(60);
    world.refresher.round();
    assert_eq!(world.alerts().len(), 2);
}

#[test]
fn a_job_reads_only_the_skills_pinned_to_it_at_their_version() {
    let world = World::new("pinned");
    world.file("tables/SKILL.md", &skill("tables", "Tables"));
    world.file("grilling/SKILL.md", &skill("grilling", "Grill"));
    let first = world.push();
    world.refresher.round();

    let config = world.refresher.config.get();
    let mut routing = config.park_routing();
    routing.activating.insert(
        "surveyor".into(),
        crate::store::Activating {
            wake_on: vec![],
            max_parallel: 1,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = Store::open_configured(&config, world.clock.clone())
        .unwrap()
        .with_routing(routing);
    let ticket = crate::store::testing::ticket(&store, "a job with a skill", &[]);
    store
        .claim(ticket.id, "lane", Duration::from_secs(600))
        .unwrap();
    let run = store.start_run(ticket.id, "lane").unwrap();
    let job = store.new_job(run, ticket.id, JobKind::Build).unwrap();
    let named = [("tables".to_string(), SkillUse::Useful)].into();
    let index = Pack::of(&config).unwrap().state().index;
    let (pin, _) = Pin::of("example/skills", "build", &named, index.as_ref());
    store.set_job_skills(job.id, &pin).unwrap();
    let activation = store
        .start_activation(
            "surveyor",
            crate::store::Subject::parse("improve").unwrap(),
            "owner",
        )
        .unwrap();
    let started = crate::store::Started {
        key: activation.job_key(),
        ..Default::default()
    };
    store.mark_running(activation.id, &started).unwrap();
    let (role_pin, _) = Pin::for_role("example/skills", "surveyor", &named, index.as_ref());
    store
        .set_activation_skills(activation.id, &role_pin)
        .unwrap();
    store
        .issue_activation_token(
            activation.id,
            "surveyor",
            &actor::hash("yard_role_pin"),
            Timestamp(i64::MAX / 2),
        )
        .unwrap();
    let issue = |identity: &str, text: &str, job: &str| {
        let token = crate::store::NewToken {
            identity: identity.to_string(),
            hash: actor::hash(text),
            scope: json!({"job": job}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: Some(Timestamp(i64::MAX / 2)),
        };
        store.issue_token(&token, "admin").unwrap();
    };
    issue("lane:t-2", "yard_pinned", &job.key);
    let review = |text: &str, job: &str| {
        store
            .issue_reviewer_token(ticket.id, "lane", &actor::hash(text), job)
            .unwrap();
    };
    review("yard_reviewer", &job.key);

    // The branch is rewritten past the pinned version, and the clone pruned.
    world.file("tables/SKILL.md", &skill("tables", "Changed"));
    let work = world.dir.join("work");
    git(&work, &["commit", "-q", "-a", "--amend", "-m", "rewritten"]);
    git(&work, &["push", "-q", "-f", "../pack.git", "trunk"]);
    world.refresher.round();
    let clone = config.jobs.state.join("skills/example/skills/pack.git");
    git(&clone, &["gc", "-q", "--prune=now"]);

    for token in ["yard_pinned", "yard_reviewer"] {
        let ask = |command| {
            world
                .ask(token, Command::Skill { command })
                .map(|output| output.text)
        };
        let show = |name: &str| {
            ask(SkillCommand::Show {
                name: name.to_string(),
                file: None,
                out: None,
            })
        };
        let shown = show("tables").unwrap();
        assert!(
            shown.contains("description: Tables\n")
                && shown.contains(&format!("at version {first}")),
            "{token}: {shown}"
        );
        let other = show("grilling").unwrap_err();
        assert!(other.contains("no skill"), "{token}: {other}");
        let listed = ask(SkillCommand::List { words: Vec::new() }).unwrap();
        assert!(
            listed.contains("tables") && !listed.contains("grilling"),
            "{token}: {listed}"
        );
    }
    // A role reads every skill at the pinned version, not just its selection.
    for name in ["tables", "grilling"] {
        let shown = world
            .ask(
                "yard_role_pin",
                Command::Skill {
                    command: SkillCommand::Show {
                        name: name.into(),
                        file: None,
                        out: None,
                    },
                },
            )
            .unwrap()
            .text;
        assert!(shown.contains(&format!("at version {first}")), "{shown}");
        if name == "tables" {
            assert!(shown.contains("description: Tables\n"), "{shown}");
        }
    }
    let unpinned = store.new_job(run, ticket.id, JobKind::Review).unwrap();
    review("yard_unpinned", &unpinned.key);
    let command = SkillCommand::List { words: Vec::new() };
    let none = world
        .ask("yard_unpinned", Command::Skill { command })
        .unwrap_err();
    assert!(none.contains("its job's node names no skill"), "{none}");

    // `[skills]` gone while the job runs: its pin still names the pack.
    let mut unset = (*config).clone();
    unset.skills = None;
    let command = SkillCommand::List { words: Vec::new() };
    let kept = skill_command(&command, &unset, world.clock.now(), None, Some(&pin)).unwrap();
    assert!(kept.text.contains("tables"), "{}", kept.text);
}

#[test]
fn an_activation_pinned_before_the_first_fetch_reports_an_unread_pack() {
    let world = World::new("role-unread");
    let config = world.refresher.config.get();
    let (pin, _) = Pin::for_role("example/skills", "surveyor", &Default::default(), None);
    let list = SkillCommand::List { words: vec![] };
    let error = |config: &crate::config::Config| {
        skill_command(&list, config, world.clock.now(), None, Some(&pin))
            .unwrap_err()
            .to_string()
    };
    assert!(error(&config).contains("has not been read yet"));
    world.file("tables/SKILL.md", &skill("tables", "Tables"));
    world.push();
    world.refresher.round();
    assert!(error(&config).contains("has not been read yet"));
}

#[test]
fn a_job_of_no_skill_is_refused_and_no_skills_table_says_the_pack_is_not_set_up() {
    let world = World::new("refused");
    let list = || Command::Skill {
        command: SkillCommand::List { words: Vec::new() },
    };
    let lane = world.ask(LANE, list()).unwrap_err();
    assert!(lane.contains("its job's node names no skill"), "{lane}");

    let dir = TempDir::new("skills", "unset");
    let server = server(&live(&write(&dir, |text| text)));
    let request = Request {
        command: list(),
        stdin: String::new(),
        token: None,
    };
    let Response::Error(error) = server.answer(&request) else {
        panic!("a pack with no [skills]");
    };
    assert!(error.to_string().contains("not set up"), "{error}");
}
