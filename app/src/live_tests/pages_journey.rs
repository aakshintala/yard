//! The spend dashboard, from the guide a role publishes it from to the page the owner reads.
//! Edit it for: that path on a real `yardd`.

use super::*;
use crate::ui_tests::tap;

/// The dashboard as `yard/briefs/spend-page.md` gives it to a role.
fn spend_page() -> String {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("../yard/briefs/spend-page.md");
    let guide = std::fs::read_to_string(guide).unwrap();
    let page = guide.split("```json\n").nth(1).unwrap();
    page.split("\n```").next().unwrap().to_owned()
}

#[test]
fn the_owner_opens_the_spend_dashboard_a_role_published() {
    let mut live = Live::start("spend dashboard");
    let file = live.dir.join("spend.json");
    std::fs::write(&file, spend_page()).unwrap();
    run(&built().yard, |c| {
        c.arg("--config")
            .arg(live.dir.join("yard.toml"))
            .args(["page", "check"])
            .arg(&file)
    });
    // The store is changed only while its sole writer is stopped.
    live.daemon.kill().unwrap();
    live.daemon.wait().unwrap();
    run(&built().app_store, |c| {
        c.arg(&live.dir).args(["page", "spend"]).arg(&file)
    });
    live.daemon = spawn_daemon(&built().yardd, &live.dir);
    let start = Instant::now();
    while nav::get(&*live.http, &live.origin).is_err() {
        assert!(start.elapsed() < Duration::from_secs(60), "yardd is back");
        std::thread::sleep(Duration::from_millis(100));
    }

    let mut rt = live.app(MAC);
    rt.update(|_, tx| tx.scroll_into_view_in("home-list", "home-pages"));
    rt.frame(1.0 / 60.0);
    tap(&mut rt, "home-pages");
    redrawn(&mut rt, "the page in the list", |rt| {
        has(rt, "pages-open-spend")
    });
    tap(&mut rt, "pages-open-spend");
    redrawn(&mut rt, "the figures", |rt| shows(rt, "Figures from"));
    for words in [
        "Flywheel",
        "US dollars at list price",
        "Today, list price",
        "$0.00",
        "No merges",
        "Runs with no cost",
        "By model",
        "By kind of work",
        "Subscription quota left",
    ] {
        assert!(shows(&rt, words), "{words}: {:?}", texts(&rt));
    }
    assert!(!shows(&rt, "Not refreshed"), "{:?}", texts(&rt));
}
