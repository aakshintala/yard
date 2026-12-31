//! The quota feed (models.md section 2, D-183-1) and the picks its readings
//! give (section 3), on a fake feed serving the feed's shape.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::*;
use crate::config::QuotaProvider;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::live::{Model, pick_from};
use crate::ports::job_runner::{JobKind, JobSpec};
use crate::store::TicketKind;
use crate::testing::TempDir;
use crate::types::{TicketId, Tier};

#[path = "tests/pace.rs"]
mod pace;

const NOW: &str = "2026-12-13T12:00:00Z";

fn now() -> Timestamp {
    crate::store::parse_stamp(NOW).unwrap()
}

/// A feed body listing `providers`, as the quota service serves it.
fn feed(providers: Value) -> String {
    json!({"generatedAt": NOW, "providers": providers, "disabledProviderIds": []}).to_string()
}

/// A provider read at [`NOW`] with `status` and its `quotas`.
fn provider(id: &str, status: &str, quotas: Value) -> Value {
    json!({"id": id, "status": status, "capturedAt": NOW, "quotas": quotas})
}

fn limit(key: &str, left: i64, resets_at: &str, status: &str) -> Value {
    json!({"key": key, "percentRemaining": left, "resetsAt": resets_at, "status": status})
}

/// Sets the field at `path` in `entry`, or removes it for `None`.
fn set(entry: &mut Value, path: &[&str], value: Option<Value>) {
    let (last, parents) = path.split_last().unwrap();
    let mut at = entry;
    for step in parents {
        at = match step.parse::<usize>() {
            Ok(index) => &mut at[index],
            Err(_) => &mut at[*step],
        };
    }
    let object = at.as_object_mut().unwrap();
    match value {
        Some(value) => {
            object.insert(last.to_string(), value);
        }
        None => {
            object.remove(*last);
        }
    }
}

/// A store at [`NOW`] holding the readings of one read of `body`.
fn store_with(name: &str, body: &str) -> (Store, Arc<FakeClock>, TempDir) {
    let dir = TempDir::new("quota-feed", name);
    let clock = Arc::new(FakeClock::new(now()));
    let store = Store::open(&dir.path().join("yard.db"), clock.clone()).unwrap();
    store
        .set_feed_readings(&parse(body).unwrap().readings)
        .unwrap();
    (store, clock, dir)
}

fn entry(model: &str, provider: &str, quota_key: Option<&str>) -> Model {
    Model {
        model: model.to_string(),
        effort: None,
        family: "family-a".to_string(),
        provider: provider.to_string(),
        quota_key: quota_key.map(str::to_string),
        harness: None,
        equal: false,
    }
}

fn spec(quota: QuotaView) -> JobSpec {
    JobSpec {
        edit: false,
        ticket: TicketId(1),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Build,
        worktree: PathBuf::new(),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        not_harness: Vec::new(),
        quota,
        head: None,
        token: None,
        models: None,
        command: None,
        builds: None,
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

/// The model the pick takes from `list` with `quota`.
fn chosen(list: &[Model], quota: QuotaView) -> Option<String> {
    pick_from(list, &spec(quota))
        .chosen
        .map(|chosen| chosen.model)
}

/// D-183-1: one reading per provider, with the lowest percent left and
/// that limit's reset, and one per quota under `<id>#<key>`; `at` is the
/// provider's `capturedAt`. A disabled provider gives none, and a status
/// the feed does not define is `unknown`.
#[test]
fn the_feed_gives_a_reading_per_provider_and_per_quota() {
    let body = json!({
        "generatedAt": NOW,
        "providers": [
            {"id": "claude", "status": "warning", "capturedAt": "2026-12-13T11:58:30.250Z",
             "quotas": [
                {"key": "weekly", "percentRemaining": 37,
                 "resetsAt": "2026-12-16T18:00:00+02:00", "status": "healthy"},
                {"key": "session", "percentRemaining": 12.4,
                 "resetsAt": "2026-12-13T15:00:00Z", "status": "odd"}]},
            {"id": "off", "status": "healthy", "capturedAt": NOW, "quotas": []}],
        "disabledProviderIds": ["off"],
        "extra": true
    })
    .to_string();

    let readings = parse(&body).unwrap().readings;

    let at = crate::store::parse_stamp("2026-12-13T11:58:30Z").unwrap();
    let weekly_reset = crate::store::parse_stamp("2026-12-16T16:00:00Z").unwrap();
    let session_reset = crate::store::parse_stamp("2026-12-13T15:00:00Z").unwrap();
    let got: Vec<(&str, &str, Option<i64>, Option<Timestamp>)> = readings
        .iter()
        .map(|r| (r.provider.as_str(), r.status.as_str(), r.left, r.resets_at))
        .collect();
    assert_eq!(
        got,
        [
            ("claude#weekly", "healthy", Some(37), Some(weekly_reset)),
            ("claude#session", "unknown", Some(12), Some(session_reset)),
            ("claude", "warning", Some(12), Some(session_reset)),
        ]
    );
    assert!(readings.iter().all(|r| r.at == at && r.source == "feed"));
}

/// A body not of the feed's shape is a failed read: the reader logs it and
/// the last readings stand.
#[test]
fn a_body_not_of_the_feeds_shape_leaves_the_last_readings() {
    assert!(parse("{}").is_err());
    assert!(parse(r#"{"generatedAt": "x", "providers": [], "disabledProviderIds": []}"#).is_err());
    assert!(
        parse(&feed(json!([{"status": "healthy"}]))).is_err(),
        "an entry with no id"
    );

    let (store, _clock, _dir) = store_with("bad-shape", &feed(json!([])));
    let ticket = crate::store::testing::ticket(&store, "open", &[]);
    assert_eq!(ticket.state, crate::store::TicketState::Open);
    let bodies = Mutex::new(vec![
        "{}".to_string(),
        feed(json!([provider("a", "depleted", json!([]))])),
    ]);
    let fetch: Fetch = Arc::new(move |_| Ok(bodies.lock().unwrap().pop().unwrap()));
    let mut reader = Reader::new(fetch);
    let quota = Quota {
        feed: Some("http://quota.invalid/v1".to_string()),
        ..Quota::default()
    };
    let every = Duration::from_secs(quota.refresh_secs);

    // The first read stores provider `a`.
    reader.turn(&store, &quota, Duration::ZERO);
    crate::testing::wait::wait_until("the first read is stored", || {
        reader.turn(&store, &quota, Duration::ZERO);
        !store.quota_readings().unwrap().is_empty()
    });
    // The second, a refresh later, is not the feed's shape.
    reader.turn(&store, &quota, every);
    crate::testing::wait::wait_until("the second read ends", || {
        reader.turn(&store, &quota, every);
        reader.pending.is_none()
    });
    let left: Vec<String> = store
        .quota_readings()
        .unwrap()
        .into_iter()
        .map(|r| r.provider)
        .collect();
    assert_eq!(left, ["a"]);
}

/// t-1380: a provider the feed has never read has no `capturedAt`, and it
/// does not discard another provider's reading.
#[test]
fn a_provider_never_read_does_not_discard_the_others() {
    let (store, _clock, _dir) = store_with("never-read", &feed(json!([])));
    crate::store::testing::ticket(&store, "open", &[]);
    let body = feed(json!([
        provider("claude", "healthy", json!([limit("weekly", 50, NOW, "healthy")])),
        {"id": "cursor", "status": "unknown", "quotas": []},
    ]));
    let mut reader = Reader::new(Arc::new(move |_| Ok(body.clone())));
    let quota = Quota {
        feed: Some("http://quota.invalid/v1".to_string()),
        ..Quota::default()
    };
    reader.turn(&store, &quota, Duration::ZERO);
    crate::testing::wait::wait_until("the read ends", || {
        reader.turn(&store, &quota, Duration::ZERO);
        reader.pending.is_none()
    });
    let mut stored: Vec<String> = store
        .quota_readings()
        .unwrap()
        .into_iter()
        .map(|r| r.provider)
        .collect();
    stored.sort();
    assert_eq!(stored, ["claude", "claude#weekly"]);
}

/// The feed is read only while a ticket is open, once each `refresh_secs`,
/// and only when `[quota] feed` is set.
#[test]
fn the_feed_is_read_every_refresh_while_a_ticket_is_open() {
    let (store, _clock, _dir) = store_with("refresh", &feed(json!([])));
    let reads = Arc::new(Mutex::new(0));
    let counted = reads.clone();
    let fetch: Fetch = Arc::new(move |_| {
        *counted.lock().unwrap() += 1;
        Ok(feed(json!([])))
    });
    let mut reader = Reader::new(fetch);
    let mut quota = Quota::default();
    let every = Duration::from_secs(quota.refresh_secs);
    fn settle(reader: &mut Reader, store: &Store, quota: &Quota, at: Duration) {
        crate::testing::wait::wait_until("the read ends", || {
            reader.turn(store, quota, at);
            reader.pending.is_none()
        });
    }

    // No feed set: nothing is read.
    let ticket = crate::store::testing::ticket(&store, "open", &[]);
    reader.turn(&store, &quota, Duration::ZERO);
    assert!(reader.pending.is_none());
    quota.feed = Some("http://quota.invalid/v1".to_string());

    reader.turn(&store, &quota, Duration::ZERO);
    settle(&mut reader, &store, &quota, Duration::ZERO);
    reader.turn(&store, &quota, every / 2);
    assert!(reader.pending.is_none(), "read again before refresh_secs");
    reader.turn(&store, &quota, every);
    settle(&mut reader, &store, &quota, every);
    assert_eq!(*reads.lock().unwrap(), 2);

    // No ticket open: no read.
    store.close_ticket(ticket.id).unwrap();
    reader.turn(&store, &quota, every * 2);
    assert!(reader.pending.is_none());
    assert_eq!(*reads.lock().unwrap(), 2);
}

/// A read of the feed records each subscription's reading for Fuel
/// (console-api.md, System): the quota's, not the provider's own.
#[test]
fn a_read_of_the_feed_records_each_subscriptions_reading() {
    let (store, _clock, _dir) = store_with("history", &feed(json!([])));
    crate::store::testing::ticket(&store, "open", &[]);
    let body = feed(json!([provider(
        "claude",
        "healthy",
        json!([limit("weekly", 37, "2026-12-14T09:00:00Z", "healthy")])
    )]));
    let mut reader = Reader::new(Arc::new(move |_| Ok(body.clone())));
    let quota = Quota {
        feed: Some("http://quota.invalid/v1".to_string()),
        ..Quota::default()
    };
    reader.turn(&store, &quota, Duration::ZERO);
    crate::testing::wait::wait_until("the read is stored", || {
        reader.turn(&store, &quota, Duration::ZERO);
        reader.pending.is_none()
    });
    assert_eq!(
        store
            .quota_history("claude", "weekly", Timestamp(0))
            .unwrap(),
        vec![(now(), 37)]
    );
    assert!(
        store
            .quota_history("claude", "", Timestamp(0))
            .unwrap()
            .is_empty()
    );
}

/// A `depleted` reading skips its entry for the next one.
#[test]
fn a_depleted_reading_skips_its_entry() {
    let body = feed(json!([
        provider(
            "p-a",
            "depleted",
            json!([limit("weekly", 0, "2026-12-14T00:00:00Z", "depleted")])
        ),
        provider("p-b", "healthy", json!([])),
    ]));
    let (store, _clock, _dir) = store_with("depleted", &body);
    let list = [entry("a-1", "p-a", None), entry("b-1", "p-b", None)];

    let view = store.quota_view(&Quota::default()).unwrap();

    let until = crate::store::shown_at(crate::store::parse_stamp("2026-12-14T00:00:00Z").unwrap());
    assert_eq!(
        view.out.get("p-a"),
        Some(&format!("p-a depleted until {until}"))
    );
    assert_eq!(chosen(&list, view).as_deref(), Some("b-1"));
}

/// A `critical` reading is used by a ticket in flight and not to launch
/// one: the launching view keeps its entry out.
#[test]
fn critical_is_used_by_a_ticket_in_flight_and_not_to_launch_one() {
    let body = feed(json!([
        provider("p-a", "critical", json!([])),
        provider("p-b", "healthy", json!([])),
    ]));
    let (store, _clock, _dir) = store_with("critical", &body);
    let list = [entry("a-1", "p-a", None), entry("b-1", "p-b", None)];
    let only = [entry("a-1", "p-a", None)];
    let view = store.quota_view(&Quota::default()).unwrap();

    assert_eq!(chosen(&list, view.clone()).as_deref(), Some("a-1"));
    assert_eq!(
        chosen(&list, view.clone().launching()).as_deref(),
        Some("b-1")
    );
    assert_eq!(chosen(&only, view.clone().launching()), None);
    assert!(view.launching().bar("p-a", None).is_some());
}

/// An entry with no fresh reading is tried after one known to have room,
/// whatever the list order: a provider the feed does not list, one it
/// disables, a quota key it does not list, and a reading older than
/// `max_age_minutes`.
#[test]
fn unknown_is_tried_after_a_known_entry() {
    let body = json!({
        "generatedAt": NOW,
        "providers": [
            provider("p-k", "healthy", json!([limit("weekly", 70, NOW, "healthy")])),
            provider("p-off", "healthy", json!([])),
            {"id": "p-old", "status": "healthy", "quotas": [],
             "capturedAt": "2026-12-13T11:00:00Z"},
        ],
        "disabledProviderIds": ["p-off"]
    })
    .to_string();
    let (store, _clock, _dir) = store_with("unknown", &body);
    let view = store.quota_view(&Quota::default()).unwrap();
    let known = entry("k-1", "p-k", Some("weekly"));
    for unknown in [
        entry("x-1", "p-absent", None),
        entry("x-2", "p-off", None),
        entry("x-3", "p-k", Some("session")),
        entry("x-4", "p-old", None),
    ] {
        let list = [unknown.clone(), known.clone()];
        assert_eq!(
            chosen(&list, view.clone()).as_deref(),
            Some("k-1"),
            "{unknown:?}"
        );
        // Still tried when nothing known is left.
        assert_eq!(
            chosen(std::slice::from_ref(&unknown), view.clone()),
            Some(unknown.model)
        );
    }
}

/// An entry with a `quota_key` reads that quota's own status: a depleted
/// weekly limit keeps the entry out though the provider is healthy, and a
/// healthy one lets it run though another of the provider's is depleted.
#[test]
fn an_entry_with_a_quota_key_reads_that_quota() {
    let body = feed(json!([provider(
        "p-a",
        "depleted",
        json!([
            limit("weekly", 50, NOW, "healthy"),
            limit("fable", 0, "2026-12-14T00:00:00Z", "depleted"),
        ])
    )]));
    let (store, _clock, _dir) = store_with("keyed", &body);
    let view = store.quota_view(&Quota::default()).unwrap();
    let list = [
        entry("fable-1", "p-a", Some("fable")),
        entry("plain-1", "p-a", None),
        entry("weekly-1", "p-a", Some("weekly")),
    ];

    assert_eq!(chosen(&list, view).as_deref(), Some("weekly-1"));
}

/// An entry whose provider has less left than its `min_left` is skipped:
/// the lowest of the provider's quotas, or the entry's own quota.
#[test]
fn an_entry_under_min_left_is_skipped() {
    let body = feed(json!([
        provider(
            "p-a",
            "healthy",
            json!([
                limit("weekly", 40, NOW, "healthy"),
                limit("session", 8, NOW, "healthy")
            ])
        ),
        provider(
            "p-b",
            "healthy",
            json!([limit("weekly", 90, NOW, "healthy")])
        ),
    ]));
    let (store, _clock, _dir) = store_with("floor", &body);
    let mut quota = Quota::default();
    let floor = QuotaProvider {
        min_left: Some(10),
        ..QuotaProvider::default()
    };
    quota.providers.insert("p-a".to_string(), floor);
    let view = store.quota_view(&quota).unwrap();

    assert_eq!(
        view.out.get("p-a").map(String::as_str),
        Some("p-a has 8% left, under min_left 10")
    );
    let list = [entry("a-1", "p-a", None), entry("b-1", "p-b", None)];
    assert_eq!(chosen(&list, view.clone()).as_deref(), Some("b-1"));
    // The entry's own quota has 40% left: over the floor.
    let keyed = [
        entry("a-2", "p-a", Some("weekly")),
        entry("b-1", "p-b", None),
    ];
    assert_eq!(chosen(&keyed, view).as_deref(), Some("a-2"));
}

/// D-183-1, as amended by t-1380: a body whose top level lacks a field the
/// contract names, whose `generatedAt` is not a time, or whose provider has
/// no `id`, is a failed read, so the last readings stand. Fields not named
/// are ignored.
#[test]
fn a_body_missing_a_top_level_field_is_a_failed_read() {
    let whole = json!({
        "generatedAt": NOW,
        "providers": [provider("a", "healthy", json!([limit("weekly", 50, NOW, "healthy")]))],
        "disabledProviderIds": []
    });
    assert!(parse(&whole.to_string()).is_ok());
    for field in ["generatedAt", "providers", "disabledProviderIds"] {
        let mut body = whole.clone();
        body.as_object_mut().unwrap().remove(field);
        assert!(
            parse(&body.to_string()).is_err(),
            "{field} missing, yet read"
        );
    }
    let mut body = whole.clone();
    body["providers"][0].as_object_mut().unwrap().remove("id");
    assert!(
        parse(&body.to_string()).is_err(),
        "a provider with no id, yet read"
    );
    // A time that is not RFC 3339 is a failed read: no offset past `23:59`,
    // no sign or short field in an offset, no empty fraction.
    for bad in [
        "noon",
        "2026-12-13T12:00:00+99:99",
        "2026-12-13T12:00:00+24:00",
        "2026-12-13T12:00:00+01:60",
        "2026-12-13T12:00:00+1:00",
        "2026-12-13T12:00:00++1:00",
        "2026-12-13T12:00:00.Z",
        "2026-12-13T12:00:00",
        "2026-13-13T12:00:00Z",
    ] {
        let mut body = whole.clone();
        body["generatedAt"] = json!(bad);
        assert!(
            parse(&body.to_string()).is_err(),
            "generatedAt {bad}, yet read"
        );
    }
    for good in ["2026-12-13T12:00:00+23:59", "2026-12-13T12:00:00.5-05:30"] {
        let mut body = whole.clone();
        body["generatedAt"] = json!(good);
        assert!(parse(&body.to_string()).is_ok(), "{good}");
    }
}

/// t-1380 (D-1380-1): a provider entry that cannot be read is reported with
/// why, and the other providers are read, quotas and all. Its `status`,
/// `capturedAt` and `quotas`, and each quota's `key` and `status`, are
/// required, and a `resetsAt` or `percentRemaining` present but bad, a null
/// included, makes the entry unreadable.
#[test]
fn a_provider_entry_that_cannot_be_read_is_reported_and_the_others_are_read() {
    let good = provider("a", "healthy", json!([limit("weekly", 50, NOW, "healthy")]));
    let broken: [(Vec<&str>, Option<Value>); 13] = [
        (vec!["status"], None),
        (vec!["status"], Some(json!(5))),
        (vec!["capturedAt"], None),
        (vec!["capturedAt"], Some(json!("noon"))),
        (vec!["quotas"], None),
        (vec!["quotas"], Some(json!("none"))),
        (vec!["quotas", "0", "key"], None),
        (vec!["quotas", "0", "status"], None),
        (vec!["quotas", "0", "resetsAt"], Some(json!("noon"))),
        (vec!["quotas", "0", "resetsAt"], Some(json!(5))),
        (vec!["quotas", "0", "resetsAt"], Some(Value::Null)),
        (vec!["quotas", "0", "percentRemaining"], Some(Value::Null)),
        (
            vec!["quotas", "0", "percentRemaining"],
            Some(json!("fifty")),
        ),
    ];
    for (path, value) in broken {
        let mut bad = provider("b", "healthy", json!([limit("weekly", 50, NOW, "healthy")]));
        set(&mut bad, &path, value);
        let parsed = parse(&feed(json!([good.clone(), bad]))).unwrap();
        let unreadable: Vec<&str> = parsed
            .unreadable
            .iter()
            .map(|(id, _)| id.as_str())
            .collect();
        assert_eq!(unreadable, ["b"], "{path:?}");
        let providers: Vec<&str> = parsed
            .readings
            .iter()
            .map(|r| r.provider.as_str())
            .collect();
        assert_eq!(providers, ["a#weekly", "a"], "{path:?}");
    }
}

/// t-1380 (D-1380-1): a quota with no `resetsAt` keeps its percent and has
/// no reset; a quota with no `percentRemaining` keeps its status, has no
/// percent, and is left out of the provider's lowest.
#[test]
fn a_quota_without_its_reset_or_its_percent_keeps_what_it_has() {
    let mut no_reset = limit("weekly", 50, NOW, "healthy");
    set(&mut no_reset, &["resetsAt"], None);
    let parsed = parse(&feed(json!([provider("a", "healthy", json!([no_reset]))]))).unwrap();
    assert!(parsed.unreadable.is_empty());
    let quota = parsed
        .readings
        .iter()
        .find(|r| r.provider == "a#weekly")
        .unwrap();
    assert_eq!(
        (quota.status.as_str(), quota.left, quota.resets_at),
        ("healthy", Some(50), None)
    );
    let whole = parsed.readings.iter().find(|r| r.provider == "a").unwrap();
    assert_eq!((whole.left, whole.resets_at), (Some(50), None));

    let mut no_percent = limit("session", 20, NOW, "warning");
    set(&mut no_percent, &["percentRemaining"], None);
    let weekly = limit("weekly", 30, "2026-12-14T00:00:00Z", "healthy");
    let parsed = parse(&feed(json!([
        provider("a", "warning", json!([no_percent, weekly])),
        provider(
            "b",
            "healthy",
            json!([{"key": "weekly", "resetsAt": NOW, "status": "healthy"}])
        ),
    ])))
    .unwrap();
    assert!(parsed.unreadable.is_empty());
    let session = parsed
        .readings
        .iter()
        .find(|r| r.provider == "a#session")
        .unwrap();
    assert_eq!(
        (session.status.as_str(), session.left, session.resets_at),
        ("warning", None, Some(now()))
    );
    let whole = parsed.readings.iter().find(|r| r.provider == "a").unwrap();
    assert_eq!(
        whole.left,
        Some(30),
        "the quota with no percent is left out of the lowest"
    );
    assert_eq!(
        whole.resets_at,
        Some(crate::store::parse_stamp("2026-12-14T00:00:00Z").unwrap())
    );
    let alone = parsed.readings.iter().find(|r| r.provider == "b").unwrap();
    assert_eq!((alone.status.as_str(), alone.left), ("healthy", None));
}

/// RFC 3339 allows a lowercase `t` and `z` (F-3296): the same readings come
/// back, in `generatedAt`, `capturedAt` and `resetsAt` alike.
#[test]
fn a_lowercase_t_and_z_in_a_time_read_as_the_uppercase_do() {
    let body = |at: &str| {
        json!({
            "generatedAt": at,
            "providers": [{"id": "a", "status": "healthy", "capturedAt": at,
                           "quotas": [{"key": "weekly", "percentRemaining": 50,
                                       "resetsAt": at, "status": "healthy"}]}],
            "disabledProviderIds": []
        })
        .to_string()
    };
    let upper = parse(&body("2026-12-13T12:00:00Z")).unwrap().readings;
    assert!(!upper.is_empty());
    for lower in [
        "2026-12-13t12:00:00Z",
        "2026-12-13t12:00:00z",
        "2026-12-13T12:00:00z",
    ] {
        assert_eq!(parse(&body(lower)).unwrap().readings, upper, "{lower}");
    }
    assert_eq!(
        parse(&body("2026-12-13t12:00:00.5+00:00"))
            .unwrap()
            .readings,
        upper,
        "a lowercase t with an offset"
    );
}

/// A provider the feed lists as disabled is not read: an entry for it that
/// could not be read is no failure, and gives no readings.
#[test]
fn a_disabled_provider_is_not_read() {
    let body = json!({
        "generatedAt": NOW,
        "providers": [
            provider("a", "healthy", json!([limit("weekly", 50, NOW, "healthy")])),
            {"id": "off", "status": 5, "capturedAt": "noon"},
        ],
        "disabledProviderIds": ["off"]
    });
    let parsed = parse(&body.to_string()).unwrap();
    assert!(parsed.unreadable.is_empty());
    let providers: Vec<&str> = parsed
        .readings
        .iter()
        .map(|r| r.provider.as_str())
        .collect();
    assert_eq!(providers, ["a#weekly", "a"]);
}

/// t-1380: a claude entry that turns bad after a good read keeps its last
/// reading, so it still holds `min_left`, until `max_age_minutes` passes.
#[test]
fn a_provider_that_turns_bad_keeps_its_reading_and_its_floor() {
    let (store, clock, _dir) = store_with("turns-bad", &feed(json!([])));
    crate::store::testing::ticket(&store, "open", &[]);
    let mut bad = provider(
        "claude",
        "healthy",
        json!([limit("weekly", 15, NOW, "healthy")]),
    );
    set(&mut bad, &["capturedAt"], Some(json!("noon")));
    // The reader takes the last of the list first: the good read, then the bad.
    let bodies = Mutex::new(vec![
        feed(json!([bad])),
        feed(json!([provider(
            "claude",
            "healthy",
            json!([limit("weekly", 15, NOW, "healthy")])
        )])),
    ]);
    let fetch: Fetch = Arc::new(move |_| Ok(bodies.lock().unwrap().pop().unwrap()));
    let mut reader = Reader::new(fetch);
    let mut quota = Quota {
        feed: Some("http://quota.invalid/v1".to_string()),
        ..Quota::default()
    };
    quota.providers.insert(
        "claude".to_string(),
        QuotaProvider {
            min_left: Some(20),
            ..QuotaProvider::default()
        },
    );
    let every = Duration::from_secs(quota.refresh_secs);

    reader.turn(&store, &quota, Duration::ZERO);
    crate::testing::wait::wait_until("the good read is stored", || {
        reader.turn(&store, &quota, Duration::ZERO);
        reader.pending.is_none()
    });
    assert!(store.quota_view(&quota).unwrap().out.contains_key("claude"));

    reader.turn(&store, &quota, every);
    crate::testing::wait::wait_until("the bad read ends", || {
        reader.turn(&store, &quota, every);
        reader.pending.is_none()
    });
    assert!(reader.unreadable.contains_key("claude"));
    assert!(
        store.quota_view(&quota).unwrap().out.contains_key("claude"),
        "the last reading still holds the floor"
    );

    clock.advance(Duration::from_secs(31 * 60));
    assert!(
        !store.quota_view(&quota).unwrap().out.contains_key("claude"),
        "past max_age_minutes the reading is unknown"
    );
}

/// t-1380 (D-1380-1): a null `percentRemaining` or `resetsAt` is present but
/// bad, so claude's last readings stand and still hold `min_left`, while the
/// other provider's new reading is stored.
#[test]
fn a_null_quota_field_keeps_the_providers_readings_and_its_peer_updates() {
    for field in ["percentRemaining", "resetsAt"] {
        let claude = |left| {
            provider(
                "claude",
                "healthy",
                json!([limit("weekly", left, NOW, "healthy")]),
            )
        };
        let peer = |left| {
            provider(
                "peer",
                "healthy",
                json!([limit("weekly", left, NOW, "healthy")]),
            )
        };
        let (store, _clock, _dir) = store_with(
            &format!("null-{field}"),
            &feed(json!([claude(15), peer(80)])),
        );
        crate::store::testing::ticket(&store, "open", &[]);
        // Its percent, when it is not the null, is over the floor.
        let mut bad = claude(90);
        set(&mut bad, &["quotas", "0", field], Some(Value::Null));
        let body = feed(json!([bad, peer(60)]));
        let mut reader = Reader::new(Arc::new(move |_| Ok(body.clone())));
        let mut quota = Quota {
            feed: Some("http://quota.invalid/v1".to_string()),
            ..Quota::default()
        };
        quota.providers.insert(
            "claude".to_string(),
            QuotaProvider {
                min_left: Some(20),
                ..QuotaProvider::default()
            },
        );

        reader.turn(&store, &quota, Duration::ZERO);
        crate::testing::wait::wait_until("the read with the null ends", || {
            reader.turn(&store, &quota, Duration::ZERO);
            reader.pending.is_none()
        });

        let readings = store.quota_readings().unwrap();
        let left = |provider: &str| {
            let reading = readings.iter().find(|r| r.provider == provider);
            reading.unwrap().left
        };
        for (provider, percent) in [
            ("claude", 15),
            ("claude#weekly", 15),
            ("peer", 60),
            ("peer#weekly", 60),
        ] {
            assert_eq!(left(provider), Some(percent), "{field}: {provider}");
        }
        assert!(
            store.quota_view(&quota).unwrap().out.contains_key("claude"),
            "{field}: the last reading still holds the floor"
        );
    }
}

/// A floor reads the percent left as the feed gives it: 9.6 is under a
/// `min_left` of 10 and 19.6 under 20, and the provider's reset is its
/// tightest quota's even when two quotas round to one whole percent.
#[test]
fn a_floor_and_the_tightest_quota_read_the_percent_as_the_feed_gives_it() {
    let fraction = |key: &str, left: f64, reset: &str| json!({"key": key, "percentRemaining": left, "resetsAt": reset, "status": "healthy"});
    let body = feed(json!([
        provider("p-a", "healthy", json!([fraction("weekly", 9.6, NOW)])),
        provider("p-b", "healthy", json!([fraction("weekly", 19.6, NOW)])),
        provider(
            "p-c",
            "healthy",
            json!([
                fraction("weekly", 40.7, "2026-12-16T00:00:00Z"),
                fraction("session", 40.2, "2026-12-13T15:00:00Z"),
            ])
        ),
    ]));
    let (store, _clock, _dir) = store_with("fraction", &body);
    let mut quota = Quota::default();
    for (provider, floor) in [("p-a", 10), ("p-b", 20)] {
        let min_left = Some(floor);
        let floor = QuotaProvider {
            min_left,
            ..QuotaProvider::default()
        };
        quota.providers.insert(provider.to_string(), floor);
    }

    let view = store.quota_view(&quota).unwrap();

    assert!(view.out.contains_key("p-a"), "{view:?}");
    assert!(view.out.contains_key("p-b"), "{view:?}");
    let reset = store.feed_reset("p-c", None, &quota).unwrap();
    assert_eq!(
        reset,
        Some(crate::store::parse_stamp("2026-12-13T15:00:00Z").unwrap())
    );
}

/// A status the feed does not define is `unknown`, but its percent left
/// still meets the floor: with 5% left and a `min_left` of 20 its entry is
/// out; with 50% it is not out, and not known to have room.
#[test]
fn an_unrecognised_status_still_meets_the_floor() {
    let body = feed(json!([
        provider(
            "p-a",
            "new-status",
            json!([limit("weekly", 5, NOW, "new-status")])
        ),
        provider(
            "p-b",
            "new-status",
            json!([limit("weekly", 50, NOW, "new-status")])
        ),
    ]));
    let (store, _clock, _dir) = store_with("unknown-floor", &body);
    let mut quota = Quota::default();
    for provider in ["p-a", "p-b"] {
        let floor = QuotaProvider {
            min_left: Some(20),
            ..QuotaProvider::default()
        };
        quota.providers.insert(provider.to_string(), floor);
    }

    let view = store.quota_view(&quota).unwrap();

    assert!(view.out.contains_key("p-a"), "{view:?}");
    assert!(!view.out.contains_key("p-b"), "{view:?}");
    assert!(!view.is_known("p-b", None), "{view:?}");
    let list = [entry("a-1", "p-a", None), entry("b-1", "p-b", None)];
    assert_eq!(chosen(&list, view).as_deref(), Some("b-1"));
}

/// The feed's last reading stands again once a job's `depleted` has reset:
/// a provider the feed read as depleted is not `unknown` after the job's
/// time, so no job starts on it.
#[test]
fn a_feed_reading_held_under_a_job_reading_stands_when_the_job_reading_resets() {
    let body = feed(json!([provider(
        "p-a",
        "depleted",
        json!([limit("weekly", 0, "2026-12-14T00:00:00Z", "depleted")])
    )]));
    let (store, clock, _dir) = store_with("held-feed", &body);
    let until = Timestamp(now().0 + 5 * 60_000);
    store.quota_depleted("p-a", until).unwrap();
    let quota = Quota {
        max_age_minutes: 60,
        ..Quota::default()
    };
    // The feed is read again while the job's reading holds.
    store
        .set_feed_readings(&parse(&body).unwrap().readings)
        .unwrap();
    let view = store.quota_view(&quota).unwrap();
    assert!(view.held.contains_key("p-a"), "{view:?}");

    clock.step(Timestamp(until.0 + 1));
    let view = store.quota_view(&quota).unwrap();
    assert!(view.held.is_empty(), "{view:?}");
    assert!(view.out.contains_key("p-a"), "{view:?}");
    let list = [entry("a-1", "p-a", None), entry("b-1", "p-b", None)];
    assert_eq!(chosen(&list, view).as_deref(), Some("b-1"));
}

/// A `job` reading of `depleted` outlasts a newer feed reading until its
/// time, and the feed's reading holds after it.
#[test]
fn a_job_depleted_reading_outlasts_a_newer_feed_reading_until_its_time() {
    let healthy = feed(json!([provider("p-a", "healthy", json!([]))]));
    let (store, clock, _dir) = store_with("job-wins", &healthy);
    let until = Timestamp(now().0 + 60 * 60_000);
    store.quota_depleted("p-a", until).unwrap();
    let list = [entry("a-1", "p-a", None), entry("b-1", "p-b", None)];

    clock.step(Timestamp(now().0 + 10 * 60_000));
    let later = feed(json!([{"id": "p-a", "status": "healthy", "quotas": [],
                             "capturedAt": "2026-12-13T12:10:00Z"}]));
    store
        .set_feed_readings(&parse(&later).unwrap().readings)
        .unwrap();
    let view = store.quota_view(&Quota::default()).unwrap();
    assert!(view.held.contains_key("p-a"), "{view:?}");
    assert_eq!(chosen(&list, view).as_deref(), Some("b-1"));

    clock.step(Timestamp(until.0 + 1));
    let after = feed(json!([{"id": "p-a", "status": "healthy", "quotas": [],
                             "capturedAt": "2026-12-13T13:00:00Z"}]));
    store
        .set_feed_readings(&parse(&after).unwrap().readings)
        .unwrap();
    let view = store.quota_view(&Quota::default()).unwrap();
    assert!(view.held.is_empty(), "{view:?}");
    assert_eq!(chosen(&list, view).as_deref(), Some("a-1"));
}

/// A session limit hidden from System still constrains the model pick.
#[test]
fn a_hidden_session_limit_still_affects_the_pick() {
    let body = feed(json!([provider(
        "p-a",
        "healthy",
        json!([
            limit("session", 11, "2026-12-13T15:00:00Z", "healthy"),
            limit("weekly", 80, "2026-12-16T00:00:00Z", "healthy")
        ])
    )]));
    let (store, _clock, _dir) = store_with("session-pick", &body);
    let list = [
        entry("a-1", "p-a", Some("session")),
        entry("b-1", "p-b", None),
    ];
    let mut quota = Quota::default();
    quota.providers.insert(
        "p-a".to_string(),
        QuotaProvider {
            min_left: Some(20),
            ..Default::default()
        },
    );
    let view = store.quota_view(&quota).unwrap();
    assert_eq!(chosen(&list, view).as_deref(), Some("b-1"));
}

/// The feed's reset for a job whose message gave none: the reset of the
/// entry's own quota, else of the provider's lowest; none from a stale
/// reading.
#[test]
fn the_feeds_reset_is_the_entrys_quota_else_the_lowest() {
    let body = feed(json!([provider(
        "p-a",
        "warning",
        json!([
            limit("weekly", 30, "2026-12-16T00:00:00Z", "healthy"),
            limit("session", 5, "2026-12-13T15:00:00Z", "warning"),
        ])
    )]));
    let (store, clock, _dir) = store_with("reset", &body);
    let quota = Quota::default();
    let at = |text: &str| Some(crate::store::parse_stamp(text).unwrap());

    let weekly = store.feed_reset("p-a", Some("weekly"), &quota).unwrap();
    assert_eq!(weekly, at("2026-12-16T00:00:00Z"));
    let lowest = store.feed_reset("p-a", None, &quota).unwrap();
    assert_eq!(lowest, at("2026-12-13T15:00:00Z"));
    let unlisted = store.feed_reset("p-a", Some("other"), &quota).unwrap();
    assert_eq!(unlisted, at("2026-12-13T15:00:00Z"));
    clock.step(Timestamp(now().0 + 31 * 60_000));
    assert_eq!(store.feed_reset("p-a", None, &quota).unwrap(), None);
}

/// The provider's `name` and a quota's `label` are stored with the quota's
/// reading. A missing, empty or non-text one leaves the entry readable, and
/// Fuel makes the name from the id or key.
#[test]
fn the_feeds_names_are_stored_and_a_bad_one_keeps_the_entry_readable() {
    let weekly = limit("weekly", 40, "2026-12-20T00:00:00Z", "healthy");
    let monthly = limit("time:Monthly", 80, "2026-12-30T00:00:00Z", "healthy");
    let mut named = provider("opencode-go", "healthy", json!([weekly, monthly]));
    set(&mut named, &["name"], Some(json!("OpenCode Go")));
    set(
        &mut named,
        &["quotas", "0", "label"],
        Some(json!("All models")),
    );
    let shown = |entry: Value| {
        let body = feed(json!([entry]));
        assert!(parse(&body).unwrap().unreadable.is_empty(), "{body}");
        let (store, _clock, _dir) = store_with("names", &body);
        let fuel = store.fuel().unwrap();
        fuel.into_iter()
            .map(|fuel| (fuel.service, fuel.limit))
            .collect::<Vec<_>>()
    };
    let pairs = |names: [(&str, &str); 2]| names.map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(
        shown(named.clone()),
        pairs([("OpenCode Go", "All models"), ("OpenCode Go", "Monthly")])
    );
    for bad in [None, Some(json!("")), Some(json!("  ")), Some(json!(7))] {
        let mut entry = named.clone();
        set(&mut entry, &["name"], bad.clone());
        set(&mut entry, &["quotas", "0", "label"], bad);
        assert_eq!(
            shown(entry),
            pairs([("Opencode Go", "Weekly"), ("Opencode Go", "Monthly")])
        );
    }
}
