//! A pipeline's review nodes each take a bit of the approval gate, so the
//! loader refuses more than it has bits for.

use super::graph::Gates;
use super::*;

/// `build -> check -> r0 -> .. -> r{n-1} -> publish -> wait_ci -> merge`.
fn with_reviews(n: usize) -> String {
    let mut text = String::from(
        "[pipeline.p]\nrounds_node = \"fix\"\n\
         [pipeline.p.build]\ntype = \"job\"\nbrief = \"build\"\ndone = \"check\"\n\
         [pipeline.p.check]\ntype = \"check\"\npass = \"r0\"\nfail = \"repair\"\n\
         [pipeline.p.repair]\ntype = \"job\"\nbrief = \"repair\"\nsession = \"continue\"\n\
         limit = { park = 2, reason = \"job_failed\" }\ndone = \"check\"\n\
         [pipeline.p.fix]\ntype = \"job\"\nbrief = \"fix\"\nsession = \"continue\"\n\
         limit = { park = 6, reason = \"round_limit\" }\ndone = \"check\"\n",
    );
    for i in 0..n {
        let next = if i + 1 == n {
            "publish".to_string()
        } else {
            format!("r{}", i + 1)
        };
        text += &format!(
            "[pipeline.p.r{i}]\ntype = \"review\"\nkind = \"code\"\n\
             approved = \"{next}\"\nfindings = \"fix\"\n"
        );
    }
    text + "[pipeline.p.publish]\ntype = \"publish\"\ndone = \"wait_ci\"\n\
            [pipeline.p.wait_ci]\ntype = \"wait_ci\"\npass = \"merge\"\n\
            [pipeline.p.merge]\ntype = \"merge\"\n"
}

#[test]
fn a_pipeline_with_more_reviews_than_the_gate_has_bits_is_refused() {
    let at_most = Gates::MAX_REVIEWS;
    let ok = load(&with_reviews(at_most));
    assert!(ok.is_ok(), "{ok:#?}");
    let faults = load(&with_reviews(at_most + 1)).unwrap_err();
    assert!(
        faults.iter().any(|f| f.contains("63 review nodes")),
        "{faults:#?}"
    );
}
