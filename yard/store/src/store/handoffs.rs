//! Handoffs (`docs/design/pipeline.md`, sections 2 and 3): the form a job
//! submits with `yard job end`, checked against its node's form and stored,
//! one per job. The shipped forms are built in here.

#[cfg(test)]
use crate::store::testing::StoreTestEnd;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::stop_notice::summary_fault;
use super::{SettingRow, SplitLimit, Store, StoreError};
use crate::values::ids::{JobId, TicketId, Timestamp};
use crate::values::runner::JobKind;

/// The largest form `yard job end` takes, in bytes.
pub const MAX_FORM_BYTES: usize = 16 * 1024;

/// The event `yard job end` appends once a form is recorded.
pub const JOB_ENDED: &str = "job.ended";

/// Who reads a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// The PR's description.
    Pr,
    Reviewer,
    /// A fresh author session.
    Author,
    /// The role a park goes to.
    Role,
}

/// What a field's value must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Text,
    /// Text, or a list of strings, which is joined with newlines before it
    /// is checked and stored (t-2520).
    Joined,
    /// One of the words given.
    Word(&'static [&'static str]),
    /// Any JSON; each string and object key in it is leak-scanned.
    Json,
    /// `{"kind": ..., "details": ...}`, with `command`, `cwd` and `refused`
    /// for a `denied`.
    Blocked,
    /// A list of strings, none blank.
    Strings,
    /// A whole number above zero.
    Count,
    /// A fix's claims: `{"F-<id>": {"claim": <word>, "line": <one line>}}`.
    Claims,
    /// A fix's evidence: `{"F-<id>": <at most 20 lines>}`, or one text of
    /// at most 20 lines for a fix sent no finding (t-1237).
    Evidence,
    /// A diagnosis's reproduction: `{"test", "command", "local", "ci_job"}`.
    Reproduce,
    /// What stopped a job, one line (console-api.md, "A stop's notice").
    Summary,
}

/// Whether a field must be given with a `done` (or a reviewer's) outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    No,
    /// Given, though it may be empty.
    Present,
    /// Given and not blank.
    Filled,
}

/// One field of a form.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    shape: Shape,
    need: Need,
    max_lines: Option<usize>,
    /// A configured form's limit in bytes.
    max_bytes: Option<usize>,
    pub readers: &'static [Reader],
}

const fn text(
    name: &'static str,
    need: Need,
    max_lines: Option<usize>,
    readers: &'static [Reader],
) -> Field {
    Field {
        name,
        shape: Shape::Text,
        need,
        max_lines,
        max_bytes: None,
        readers,
    }
}

/// A text field that also takes a list of strings, joined with newlines.
const fn joined(
    name: &'static str,
    need: Need,
    max_lines: Option<usize>,
    readers: &'static [Reader],
) -> Field {
    Field {
        shape: Shape::Joined,
        ..text(name, need, max_lines, readers)
    }
}

const fn json_field(name: &'static str, need: Need, readers: &'static [Reader]) -> Field {
    shaped(name, Shape::Json, need, readers)
}

const fn shaped(name: &'static str, shape: Shape, need: Need, readers: &'static [Reader]) -> Field {
    Field {
        name,
        shape,
        need,
        max_lines: None,
        max_bytes: None,
        readers,
    }
}

use Reader::{Author, Pr, Reviewer, Role};

/// The kinds a `question` routes by, each to the role `[questions]` names
/// for it (`docs/design/pipeline.md`, section 2).
pub const QUESTION_KINDS: &[&str] = &["design", "process", "tools"];

/// What a fix says of each finding it was sent.
pub const CLAIMS: &[&str] = &["fixed", "not_a_defect", "cannot"];
/// The most lines one finding's evidence holds (review-rounds.md, section 3).
pub const EVIDENCE_LINES: usize = 20;
/// A diagnosis's verdicts.
pub const VERDICTS: &[&str] = &["confirmed", "not_found", UNREPRODUCED];
/// The verdict of a cause found in the code that no attempt made fail.
const UNREPRODUCED: &str = "unreproduced";
/// How a reader sees [`UNREPRODUCED`].
pub const UNREPRODUCED_SHOWN: &str = "cause found, not reproduced";
/// The build's fields for the test it saw fail before the fix: its name and
/// the line it failed with. Required when the bug was never reproduced.
const FAILING_TEST: [&str; 2] = ["failing_test", "failure_line"];
/// How a `left_out` line that says why the author wrote no test starts.
pub const WHY_NO_TEST: &str = "Why no test:";
/// What a question pass says of the ticket's description
/// (`docs/design/descriptions.md`, section 3).
pub const DESCRIPTIONS: &[&str] = &["ok", "problem", "after", "problem,after"];
/// The kinds a `blocked` gives.
pub const BLOCKED_KINDS: &[&str] = &[
    "denied",
    "environment",
    "flake",
    "main_red",
    "other",
    "unfinished",
];

/// The fields of the branch every `build`, `fix` and `repair` form gives:
/// the PR's description is built from the newest of them.
const BRANCH: [Field; 4] = [
    text("changed", Need::Filled, Some(5), &[Pr, Reviewer, Role]),
    text("check", Need::Filled, Some(5), &[Pr, Reviewer]),
    text("left_out", Need::Present, None, &[Pr, Reviewer]),
    text("weakened", Need::Filled, None, &[Pr, Reviewer]),
];
const APPROACH: Field = joined("approach", Need::No, Some(20), &[Author]);
const REJECTED: Field = joined("rejected", Need::No, None, &[Author]);
const TRAPS: Field = joined("traps", Need::No, None, &[Author]);
const STATE: Field = joined("state", Need::No, None, &[Author]);
/// The fields a list of strings may stand for (t-2520): the four author
/// fields of the shipped forms, whose stored value is always a string.
const JOINED_FIELDS: [&str; 4] = ["approach", "rejected", "traps", "state"];
/// The fields an author form carries with a `question` or `blocked` outcome.
const ENDS: [Field; 5] = [
    text("question", Need::No, None, &[Role]),
    Field {
        name: "kind",
        shape: Shape::Word(QUESTION_KINDS),
        need: Need::No,
        max_lines: None,
        max_bytes: None,
        readers: &[Role],
    },
    text("checked", Need::No, None, &[Role]),
    Field {
        name: "blocked",
        shape: Shape::Blocked,
        need: Need::No,
        max_lines: None,
        max_bytes: None,
        readers: &[Role],
    },
    shaped("summary", Shape::Summary, Need::No, &[Role]),
];

/// A node's form: the outcomes it may end with and its fields.
#[derive(Debug, Clone)]
pub struct Form {
    pub name: &'static str,
    pub outcomes: &'static [&'static str],
    pub fields: Vec<Field>,
}

/// The prefix of the node a job records when its node names a `[forms.<name>]`.
pub const CONFIGURED_FORM: &str = "form:";

const AUTHOR: &[&str] = &["done", "question", "blocked"];
/// Who reads a diagnosis's fields: the builder, reviewers and roles.
const DIAGNOSIS: &[Reader] = &[Author, Reviewer, Role];
const REVIEWER: &[&str] = &["approved", "findings"];
/// A plan verify's outcomes: `done` passes the plan, `findings` sends it
/// back to the planner (`docs/design/pipeline.md`, section 1).
const PLAN_VERIFY: &[&str] = &["done", "findings", "question", "blocked"];
/// Who reads a plan: the builder, the plan's verifier, reviewers and roles.
const PLAN: &[Reader] = &[Author, Reviewer, Role];

/// The shipped form of `node` (section 3's table), or `None` for a node
/// with none.
pub fn form(node: &str) -> Option<Form> {
    let author = |name, own: &[Field]| Form {
        name,
        outcomes: AUTHOR,
        fields: own.iter().chain(&ENDS).copied().collect(),
    };
    let [changed, check, left_out, weakened] = BRANCH;
    let findings = json_field("findings", Need::Present, &[Reviewer, Role]);
    Some(match node {
        "build" => author(
            "build",
            &[
                changed,
                check,
                left_out,
                weakened,
                APPROACH,
                REJECTED,
                TRAPS,
                STATE,
                // Required when the bug was never reproduced (checked by
                // `unreproduced_faults`).
                text(FAILING_TEST[0], Need::No, Some(1), &[Pr, Reviewer, Role]),
                text(FAILING_TEST[1], Need::No, Some(1), &[Pr, Reviewer, Role]),
            ],
        ),
        "fix" => author(
            "fix",
            &[
                changed,
                check,
                left_out,
                weakened,
                APPROACH,
                REJECTED,
                TRAPS,
                STATE,
                shaped("claims", Shape::Claims, Need::No, &[Reviewer]),
                shaped("evidence", Shape::Evidence, Need::No, &[Reviewer]),
                // Yardd's own CI fix round: why the failure is not the
                // change's, which parks the ticket `ci_failed`.
                text("not_this_change", Need::No, None, &[Reviewer, Role]),
            ],
        ),
        "repair" => author(
            "repair",
            &[changed, check, left_out, weakened, TRAPS, STATE],
        ),
        // A confirmed cause also needs `cause`, `file`, `line` and
        // `reproduce`; a cause not found needs `ruled_out`; one not
        // reproduced needs `cause`, `file`, `line`, `explains` and `tried`
        // (checked by `diagnosis_faults`).
        "diagnose" => author(
            "diagnose",
            &[
                shaped("verdict", Shape::Word(VERDICTS), Need::Filled, DIAGNOSIS),
                text("symptoms", Need::Filled, None, DIAGNOSIS),
                text("cause", Need::No, None, DIAGNOSIS),
                text("file", Need::No, Some(1), DIAGNOSIS),
                shaped("line", Shape::Count, Need::No, DIAGNOSIS),
                shaped("reproduce", Shape::Reproduce, Need::No, DIAGNOSIS),
                shaped("ruled_out", Shape::Strings, Need::No, DIAGNOSIS),
                text("explains", Need::No, None, DIAGNOSIS),
                shaped("tried", Shape::Strings, Need::No, DIAGNOSIS),
                REJECTED,
                TRAPS,
                STATE,
            ],
        ),
        "questions" => author(
            "questions",
            &[
                shaped("questions", Shape::Strings, Need::Present, &[Role]),
                shaped("description", Shape::Word(DESCRIPTIONS), Need::No, &[Role]),
                // The lines the ticket will change and, over the repo's
                // `split_lines`, its slices (checked by `split_faults`).
                shaped("estimate", Shape::Count, Need::No, &[Role]),
                json_field("split", Need::No, &[Role]),
                TRAPS,
                STATE,
            ],
        ),
        // The plan, posted on the ticket; a revision answers the findings
        // the plan verify sent back.
        "plan" => author(
            "plan",
            &[text("plan", Need::Filled, None, PLAN), TRAPS, STATE],
        ),
        // A `findings` end needs at least one finding, a `done` none
        // (checked by `plan_verify_faults`).
        "plan-verify" => Form {
            name: "plan-verify",
            outcomes: PLAN_VERIFY,
            fields: std::iter::once(shaped(
                "findings",
                Shape::Strings,
                Need::No,
                &[Author, Role],
            ))
            .chain(ENDS)
            .collect(),
        },
        // The repair of a merge of main: what it resolved is the merge
        // commit; the form carries only what the next session needs.
        "merge" => author("merge", &[TRAPS, STATE]),
        "review" => Form {
            name: "review",
            outcomes: REVIEWER,
            fields: vec![findings],
        },
        // Each finding sent, open or closed, and what the `yard-verify`
        // block carried beside it (`reviewer_forms`).
        "verify" => Form {
            name: "verify",
            outcomes: REVIEWER,
            fields: vec![
                findings,
                json_field("new", Need::No, &[Reviewer, Role]),
                json_field("surveyor", Need::No, &[Role]),
                json_field("preexisting", Need::No, &[Role]),
                json_field("causes", Need::No, &[Role]),
                json_field("elsewhere", Need::No, &[Role]),
                json_field("quotes", Need::No, &[Role]),
                json_field("failed", Need::No, &[Role]),
                json_field("titles", Need::No, &[Role]),
            ],
        },
        _ => return None,
    })
}

/// The node a job of `kind` ran, for the form it ends with. A check and an
/// activation run no node with a form.
pub fn node_of(kind: JobKind) -> Option<&'static str> {
    match kind {
        JobKind::Build => Some("build"),
        JobKind::Fix => Some("fix"),
        JobKind::Diagnose => Some("diagnose"),
        JobKind::Questions => Some("questions"),
        JobKind::Review | JobKind::Behaviour => Some("review"),
        JobKind::Verify => Some("verify"),
        JobKind::Plan => Some("plan"),
        JobKind::PlanVerify => Some("plan-verify"),
        JobKind::Check | JobKind::Activation | JobKind::Helper => None,
    }
}

/// Whether `field` must be given with `outcome`. A `question` needs the
/// question, its kind and what was read first; a `blocked` needs what
/// blocked it; any other outcome needs the form's own fields.
fn needed(field: &Field, outcome: &str) -> Need {
    match (outcome, field.name) {
        ("question", "question" | "checked") => Need::Filled,
        ("question", "kind") => Need::Present,
        ("blocked", "blocked") => Need::Present,
        ("question" | "blocked", "summary") => Need::Filled,
        ("question" | "blocked", _) => Need::No,
        _ => field.need,
    }
}

/// `form` checked against `node`'s form for `outcome`: the form as stored,
/// or one line per fault, each naming its field.
pub fn validate(node: &str, outcome: &str, form_text: &str) -> Result<Value, Vec<String>> {
    let Some(shape) = form(node) else {
        return Err(vec![format!("the {node} node has no form")]);
    };
    validate_against(shape, node, outcome, form_text)
}

/// A `[forms.<name>]` of config as a form: its own fields, each text, and the
/// fields a `question` or `blocked` end carries. A field that is `required`
/// is filled with a `done`. Leaks its names: config loads once.
pub fn configured_form(name: &str, spec: &crate::values::pipeline_load::FormSpec) -> Form {
    fn leak(text: &str) -> &'static str {
        Box::leak(text.to_string().into_boxed_str())
    }
    let reader = |name: &str| match name {
        "pr" => Pr,
        "reviewer" => Reviewer,
        "author" => Author,
        _ => Role,
    };
    let own = spec.iter().map(|(field, given)| Field {
        name: leak(field),
        // The four author fields take a list here too (t-2520).
        shape: if JOINED_FIELDS.contains(&field.as_str()) {
            Shape::Joined
        } else {
            Shape::Text
        },
        need: if given.required {
            Need::Filled
        } else {
            Need::No
        },
        max_lines: given.max_lines,
        max_bytes: given.max_bytes,
        readers: Box::leak(
            given
                .readers
                .iter()
                .map(|r| reader(r))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        ),
    });
    Form {
        name: leak(name),
        outcomes: AUTHOR,
        fields: own.chain(ENDS).collect(),
    }
}

/// [`validate`] against `shape`, the form of `node`.
pub fn validate_against(
    shape: Form,
    node: &str,
    outcome: &str,
    form_text: &str,
) -> Result<Value, Vec<String>> {
    if form_text.len() > MAX_FORM_BYTES {
        return Err(vec![format!(
            "the form is {} bytes, at most {MAX_FORM_BYTES}",
            form_text.len()
        )]);
    }
    let mut faults = Vec::new();
    if !shape.outcomes.contains(&outcome) {
        faults.push(format!(
            "outcome `{outcome}`: the {} form ends with {}",
            shape.name,
            shape.outcomes.join(", ")
        ));
    }
    let mut given: Map<String, Value> = match serde_json::from_str(form_text) {
        Ok(Value::Object(map)) => map,
        Ok(_) => return Err(vec!["the form is not a JSON object".to_string()]),
        Err(error) => return Err(vec![format!("the form is not JSON: {error}")]),
    };
    join_lists(
        &mut given,
        shape
            .fields
            .iter()
            .filter(|field| field.shape == Shape::Joined)
            .map(|field| field.name),
    );
    for name in given.keys() {
        if !shape.fields.iter().any(|field| field.name == name) {
            faults.push(format!("`{name}`: not a field of the {} form", shape.name));
        }
    }
    for field in &shape.fields {
        let name = field.name;
        let Some(value) = given.get(name) else {
            if needed(field, outcome) != Need::No {
                faults.push(format!("`{name}`: required with outcome {outcome}"));
            }
            continue;
        };
        match field.shape {
            Shape::Text | Shape::Joined => {
                let Some(text) = value.as_str() else {
                    faults.push(format!("`{name}`: must be a string"));
                    continue;
                };
                if needed(field, outcome) == Need::Filled && text.trim().is_empty() {
                    faults.push(format!("`{name}`: empty"));
                }
                let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
                if let Some(max) = field.max_lines
                    && lines > max
                {
                    faults.push(format!("`{name}`: {lines} lines, at most {max}"));
                }
                if let Some(max) = field.max_bytes
                    && text.len() > max
                {
                    faults.push(format!("`{name}`: {} bytes, at most {max}", text.len()));
                }
            }
            Shape::Word(words) => match value.as_str() {
                Some(word) if words.contains(&word) => {}
                _ => faults.push(format!("`{name}`: must be one of {}", words.join(", "))),
            },
            Shape::Json => {}
            Shape::Blocked => faults.extend(blocked_faults(value)),
            Shape::Strings => match value.as_array() {
                Some(items)
                    if items
                        .iter()
                        .all(|item| item.as_str().is_some_and(|text| !text.trim().is_empty())) => {}
                _ => faults.push(format!("`{name}`: must be a list of strings, none blank")),
            },
            Shape::Count => match value.as_u64() {
                Some(n) if n > 0 => {}
                _ => faults.push(format!("`{name}`: must be a whole number above 0")),
            },
            Shape::Claims => faults.extend(claims_faults(value)),
            Shape::Evidence => faults.extend(evidence_faults(value)),
            Shape::Reproduce => faults.extend(reproduce_faults(value)),
            Shape::Summary => {
                faults.extend(summary_fault(value, needed(field, outcome) == Need::Filled))
            }
        }
    }
    if node == "diagnose" && outcome == "done" {
        faults.extend(diagnosis_faults(&given));
    }
    if node == "plan-verify" {
        faults.extend(plan_verify_faults(outcome, &given));
    }
    match faults.is_empty() {
        true => Ok(Value::Object(given)),
        false => Err(faults),
    }
}

/// The joined string of a list of strings, its items on lines of their own;
/// `None` for anything else.
fn joined_list(value: &Value) -> Option<Value> {
    let texts = value
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?;
    Some(Value::String(texts.join("\n")))
}

/// `given` with each of `names` that is a list of strings replaced by its
/// joined string. Any other value is left as it is, to be refused as before.
fn join_lists<'a>(given: &mut Map<String, Value>, names: impl IntoIterator<Item = &'a str>) {
    for name in names {
        if let Some(joined) = given.get(name).and_then(joined_list) {
            given.insert(name.to_string(), joined);
        }
    }
}

/// `form` with its joined-list fields joined, as `validate_against` stores it.
fn joined_form(form: Value) -> Value {
    let Value::Object(mut map) = form else {
        return form;
    };
    join_lists(&mut map, JOINED_FIELDS);
    Value::Object(map)
}

/// What is wrong with a plan verify's `findings` for `outcome`: a
/// `findings` end names at least one, a `done` none.
fn plan_verify_faults(outcome: &str, given: &Map<String, Value>) -> Vec<String> {
    let count = given
        .get("findings")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    match outcome {
        "findings" if count == 0 => vec!["`findings`: a findings end names at least one".into()],
        "done" if count > 0 => {
            vec!["`findings`: a done end names none; end `findings` to send the plan back".into()]
        }
        _ => Vec::new(),
    }
}

/// The finding a claim or evidence key names: `F-<id>`.
pub fn finding_key(key: &str) -> Option<i64> {
    key.strip_prefix("F-")?.parse().ok().filter(|id| *id > 0)
}

/// What is wrong with a fix's `claims`: one entry per finding, keyed
/// `F-<id>`, each a claim word and one line.
fn claims_faults(value: &Value) -> Vec<String> {
    let Some(map) = value.as_object() else {
        return vec![
            "`claims`: must be an object, `{\"F-<id>\": {\"claim\": ..., \"line\": ...}}`"
                .to_string(),
        ];
    };
    let mut faults = Vec::new();
    for (key, claim) in map {
        if finding_key(key).is_none() {
            faults.push(format!("`claims.{key}`: not a finding: keys are `F-<id>`"));
            continue;
        }
        let Some(claim) = claim.as_object() else {
            faults.push(format!(
                "`claims.{key}`: must be an object with `claim` and `line`"
            ));
            continue;
        };
        match claim.get("claim").and_then(Value::as_str) {
            Some(word) if CLAIMS.contains(&word) => {}
            _ => faults.push(format!(
                "`claims.{key}.claim`: must be one of {}",
                CLAIMS.join(", ")
            )),
        }
        match claim.get("line").and_then(Value::as_str) {
            Some(line) if line.trim().is_empty() => {
                faults.push(format!("`claims.{key}.line`: empty"))
            }
            Some(line) if line.trim().lines().count() > 1 => {
                faults.push(format!("`claims.{key}.line`: one line, not several"))
            }
            Some(_) => {}
            None => faults.push(format!("`claims.{key}.line`: required, a string")),
        }
        for field in claim.keys() {
            if !["claim", "line"].contains(&field.as_str()) {
                faults.push(format!("`claims.{key}.{field}`: not a field of a claim"));
            }
        }
    }
    faults
}

/// What is wrong with a fix's `evidence`: keyed `F-<id>`, each at most
/// [`EVIDENCE_LINES`] lines and not blank; or one text as long, the free
/// evidence of a fix a placement sent no finding (t-1237).
fn evidence_faults(value: &Value) -> Vec<String> {
    if let Some(text) = value.as_str() {
        // One text counts every line, blank ones too: blank lines are no
        // way round the limit.
        // Leading blank lines count too: they are kept in what is stored.
        let lines = text.trim_end().lines().count();
        return match lines {
            _ if text.trim().is_empty() => vec!["`evidence`: empty".to_string()],
            n if n > EVIDENCE_LINES => {
                vec![format!("`evidence`: {n} lines, at most {EVIDENCE_LINES}")]
            }
            _ => Vec::new(),
        };
    }
    let Some(map) = value.as_object() else {
        return vec![
            "`evidence`: must be an object, `{\"F-<id>\": \"...\"}`, or one text when you were sent no finding"
                .to_string(),
        ];
    };
    let mut faults = Vec::new();
    for (key, text) in map {
        if finding_key(key).is_none() {
            faults.push(format!(
                "`evidence.{key}`: not a finding: keys are `F-<id>`"
            ));
            continue;
        }
        let Some(text) = text.as_str() else {
            faults.push(format!("`evidence.{key}`: must be a string"));
            continue;
        };
        if text.trim().is_empty() {
            faults.push(format!("`evidence.{key}`: empty"));
        }
        let lines = text.lines().filter(|line| !line.trim().is_empty()).count();
        if lines > EVIDENCE_LINES {
            faults.push(format!(
                "`evidence.{key}`: {lines} lines, at most {EVIDENCE_LINES}"
            ));
        }
    }
    faults
}

/// What is wrong with a diagnosis's `reproduce`.
fn reproduce_faults(value: &Value) -> Vec<String> {
    let Some(map) = value.as_object() else {
        return vec![
            "`reproduce`: must be an object with `test`, `command`, `local`, `ci_job` and `host`"
                .to_string(),
        ];
    };
    let mut faults = Vec::new();
    let given = |key: &str| {
        map.get(key)
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
    };
    for key in ["test", "command", "ci_job", "host"] {
        if !matches!(
            map.get(key),
            None | Some(Value::Null) | Some(Value::String(_))
        ) {
            faults.push(format!("`reproduce.{key}`: must be a string or null"));
        }
    }
    if !given("test") && !given("command") {
        faults.push(
            "`reproduce`: gives no reproduction: `test` and `command` are both null".to_string(),
        );
    }
    if !map.get("local").is_some_and(Value::is_boolean) {
        faults.push(
            "`reproduce.local`: required, true or false: whether it fails where the local check runs"
                .to_string(),
        );
    }
    // A host's local check proves a fix in place of a CI job, for a cause
    // that fails elsewhere only (review-rounds.md, section 2c).
    if given("host") && (given("ci_job") || map.get("local") == Some(&Value::Bool(true))) {
        faults.push("`reproduce.host`: only with `local: false` and no `ci_job`".to_string());
    }
    // A test the diagnosis wrote (review-rounds.md, section 2e): named in
    // `test`, and the only reproduction.
    match map.get("written") {
        None => {}
        Some(Value::Bool(true)) => {
            if !given("test") {
                faults.push(
                    "`reproduce.test`: required with `written`: the test you wrote".to_string(),
                );
            }
            if !map.get("command").is_none_or(Value::is_null) {
                faults.push(
                    "`reproduce.command`: must be null with `written`: the test you wrote is the reproduction"
                        .to_string(),
                );
            }
        }
        Some(_) => faults.push("`reproduce.written`: true, or absent".to_string()),
    }
    for key in map.keys() {
        if !["test", "command", "local", "ci_job", "host", "written"].contains(&key.as_str()) {
            faults.push(format!("`reproduce.{key}`: not a field of `reproduce`"));
        }
    }
    faults
}

/// What a diagnosis that ends `done` lacks for its verdict: a confirmed
/// cause needs `cause`, `file`, `line` and `reproduce`; a cause not found
/// needs `ruled_out` with at least one entry; a cause found and not reproduced
/// needs `cause`, `file`, `line`, `explains` and `tried`, and takes neither
/// `reproduce` nor `ruled_out`. The other two take no `explains` or `tried`.
fn diagnosis_faults(given: &Map<String, Value>) -> Vec<String> {
    let verdict = given.get("verdict").and_then(Value::as_str);
    let required = |keys: &[&str], verdict: &str| {
        let mut faults = Vec::new();
        for key in keys {
            match given.get(*key) {
                None | Some(Value::Null) => {
                    faults.push(format!("`{key}`: required with verdict {verdict}"));
                }
                Some(Value::String(text)) if text.trim().is_empty() => {
                    faults.push(format!("`{key}`: empty"));
                }
                Some(_) => {}
            }
        }
        faults
    };
    let mut faults = Vec::new();
    match verdict {
        Some("confirmed") => {
            faults.extend(required(
                &["cause", "file", "line", "reproduce"],
                "confirmed",
            ));
        }
        Some(UNREPRODUCED) => {
            faults.extend(required(
                &["cause", "file", "line", "explains", "tried"],
                UNREPRODUCED,
            ));
            if given
                .get("tried")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                faults.push("`tried`: needs at least one attempt to reproduce it".to_string());
            }
            for key in ["reproduce", "ruled_out"] {
                if given.contains_key(key) {
                    faults.push(format!("`{key}`: not with verdict {UNREPRODUCED}"));
                }
            }
        }
        Some("not_found") => {
            let ruled = given
                .get("ruled_out")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty());
            if !ruled {
                faults.push(
                    "`ruled_out`: required with verdict not_found, at least one thing ruled out"
                        .to_string(),
                );
            }
        }
        _ => {}
    }
    if matches!(verdict, Some("confirmed" | "not_found")) {
        for key in ["explains", "tried"] {
            if given.contains_key(key) {
                faults.push(format!("`{key}`: only with verdict {UNREPRODUCED}"));
            }
        }
    }
    faults
}

/// What an author's `done` lacks on a ticket whose cause was found and never
/// reproduced (review-rounds.md, section 2e): a build names the test it saw
/// fail before the fix, and no author gives a reason for having no test.
fn unreproduced_faults(node: &str, form: &Value) -> Vec<String> {
    let mut faults = Vec::new();
    if node == "build" {
        for key in FAILING_TEST {
            if form[key].as_str().is_none_or(|text| text.trim().is_empty()) {
                faults.push(format!(
                    "`{key}`: required: this bug was never reproduced, so name the test that \
                     failed before the fix and the line it failed with, or end blocked"
                ));
            }
        }
    }
    let left_out = form["left_out"].as_str().unwrap_or_default();
    if left_out.lines().any(|line| why_no_test(line).is_some()) {
        faults.push(format!(
            "`left_out`: `{WHY_NO_TEST}` is not taken: this bug was never reproduced, so with \
             no test that fails before the fix the job ends blocked"
        ));
    }
    faults
}

/// The reason a `left_out` line gives for writing no test, when it is one.
pub fn why_no_test(line: &str) -> Option<&str> {
    line.trim_start_matches(['-', '*', ' ', '\t'])
        .strip_prefix(WHY_NO_TEST)
        .map(str::trim)
}

/// What is wrong with a `blocked` field.
fn blocked_faults(value: &Value) -> Vec<String> {
    let Some(map) = value.as_object() else {
        return vec!["`blocked`: must be an object with `kind` and `details`".to_string()];
    };
    let mut faults = Vec::new();
    match map.get("kind").and_then(Value::as_str) {
        Some(kind) if BLOCKED_KINDS.contains(&kind) => {}
        _ => faults.push(format!(
            "`blocked.kind`: must be one of {}",
            BLOCKED_KINDS.join(", ")
        )),
    }
    match map.get("details").and_then(Value::as_str) {
        Some(details) if !details.trim().is_empty() => {}
        _ => faults.push("`blocked.details`: required, a string".to_string()),
    }
    if map.get("kind").and_then(Value::as_str) == Some("denied") {
        for key in ["command", "cwd", "refused"] {
            match map.get(key).and_then(Value::as_str) {
                Some(text) if !text.trim().is_empty() => {}
                _ => faults.push(format!(
                    "`blocked.{key}`: required with kind denied, a string"
                )),
            }
        }
    }
    for key in map.keys() {
        if !["kind", "details", "command", "cwd", "refused"].contains(&key.as_str()) {
            faults.push(format!("`blocked.{key}`: not a field of `blocked`"));
        } else if !map[key].is_string() {
            faults.push(format!("`blocked.{key}`: must be a string"));
        }
    }
    faults
}

/// A stored handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Handoff {
    pub id: i64,
    pub job: JobId,
    pub ticket: TicketId,
    pub node: String,
    pub outcome: String,
    pub form: Value,
    pub at: Timestamp,
}

impl Handoff {
    /// A text field of the form; empty when it is absent or not text.
    pub fn text(&self, field: &str) -> &str {
        self.form
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// The fields of the newest author handoff a reviewer is sent.
pub const REVIEWER_CLAIMS: [&str; 4] = ["changed", "check", "left_out", "weakened"];
/// The fields of a bug's newest diagnosis a reviewer is sent.
pub const DIAGNOSIS_CLAIMS: [&str; 3] = ["symptoms", "cause", "verdict"];

/// The author's claims, as a review's or a verify's brief carries them
/// (`docs/design/pipeline.md`, section 3): `changed`, `check`, `left_out`
/// and `weakened` of `author`, the newest author handoff, with the failing
/// test it names when it names one, and for a bug
/// `symptoms`, `cause` and `verdict` of `diagnosis`. Only these fields are
/// read, and each only where its form gives the reviewer as a reader: what
/// the author says of its own reasoning (`approach`, `rejected`, `traps`,
/// `state`) is never sent.
pub fn reviewer_claims(
    author: Option<&Handoff>,
    diagnosis: Option<&Handoff>,
    configured: &dyn Fn(&Handoff) -> Option<Vec<String>>,
) -> String {
    let mut section = String::from(
        "## The author's claims\n\nWhat the author says of the branch, from its handoff. \
         These are claims to run and check, not facts. A `check` that does not give the \
         result it names, a `changed` the diff does not make, a `left_out` that hides a part \
         of the ticket, or a `weakened` that says `none` on a diff that removes, skips or \
         ignores a test or loosens an assertion, is a finding.\n",
    );
    let fields = |handoff: &Handoff, names: &[&str], section: &mut String| {
        // A handoff of a job node's configured form is read by that form's
        // readers: the fields it marks for the reviewer, whatever their names.
        let own = configured(handoff);
        let form = form(&handoff.node);
        let names: Vec<&str> = match &own {
            Some(fields) => fields.iter().map(String::as_str).collect(),
            None => names.to_vec(),
        };
        for name in &names {
            let for_reviewer = own.is_some()
                || form.as_ref().is_some_and(|form| {
                    form.fields.iter().any(|field| {
                        field.name == *name && field.readers.contains(&Reader::Reviewer)
                    })
                });
            if !for_reviewer {
                continue;
            }
            let text = shown(name, handoff.text(name).trim());
            // Only a bug never reproduced must name its failing test.
            if text.is_empty() && FAILING_TEST.contains(name) {
                continue;
            }
            let text = match text.is_empty() {
                true => "(empty)",
                false => text,
            };
            section.push_str(&format!("\n### `{name}`\n\n{text}\n"));
        }
    };
    match author {
        Some(author) => {
            let names = [&REVIEWER_CLAIMS[..], &FAILING_TEST[..]].concat();
            fields(author, &names, &mut section);
        }
        None => section.push_str("\nThe author recorded no handoff: judge the diff alone.\n"),
    }
    if let Some(diagnosis) = diagnosis {
        section.push_str("\n### The diagnosis\n");
        fields(diagnosis, &DIAGNOSIS_CLAIMS, &mut section);
    }
    section
}

/// A field's text as a reader sees it: the `unreproduced` verdict in words.
fn shown<'a>(name: &str, text: &'a str) -> &'a str {
    match (name, text) {
        ("verdict", UNREPRODUCED) => UNREPRODUCED_SHOWN,
        _ => text,
    }
}

/// The handoffs a new author session is sent (`docs/design/pipeline.md`,
/// sections 3 and 4): the newest of each earlier author node, whole, as
/// `handoffs` gives them. Empty when there is none.
pub fn earlier_handoffs_section(handoffs: &[Handoff], why: &str) -> String {
    if handoffs.is_empty() {
        return String::new();
    }
    let mut section = format!(
        "## Earlier work on this ticket\n\nEarlier jobs worked on this ticket in a session \
         that cannot be resumed ({why}). The newest handoff of each of their steps follows, \
         whole: what each did, how to check it, what it tried and dropped, and where it left \
         the work. The branch holds their commits.\n"
    );
    for handoff in handoffs {
        section.push_str(&format!(
            "\n### {} (job {}, ended `{}`)\n",
            handoff.node, handoff.job.0, handoff.outcome
        ));
        let Some(fields) = handoff.form.as_object() else {
            continue;
        };
        for (name, value) in fields {
            let text = match value {
                Value::String(text) => shown(name, text.trim()).to_string(),
                other => other.to_string(),
            };
            let text = match text.is_empty() {
                true => "(empty)".to_string(),
                false => text,
            };
            section.push_str(&format!("\n`{name}`:\n\n{text}\n"));
        }
    }
    section
}

/// The author nodes whose handoffs a new author session is sent, including
/// the question pass's state for the build.
pub const SESSION_NODES: &[&str] = &["questions", "diagnose", "build", "repair", "merge", "fix"];

/// The nodes whose handoffs describe the branch: the PR's description reads
/// the newest of them.
#[cfg(test)]
pub const AUTHOR_NODES: &[&str] = &["build", "fix", "repair"];

const HANDOFF_COLUMNS: &str = "id, job, ticket, node, outcome, form, at";

fn handoff_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<Handoff> {
    Ok(Handoff {
        id: row.get(0)?,
        job: JobId(row.get(1)?),
        ticket: TicketId(row.get(2)?),
        node: row.get(3)?,
        outcome: row.get(4)?,
        form: {
            let form: String = row.get(5)?;
            serde_json::from_str(&form).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    5,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?
        },
        at: Timestamp(row.get(6)?),
    })
}

/// What [`Store::end_job_within`] came to.
pub enum JobEnd {
    Ended(Handoff),
    /// Nothing was written: the form is held to the `split_lines` of `repo`,
    /// which the caller works out from `settings` as this end read them.
    NeedsSplitLimit {
        repo: String,
        settings: Result<Vec<SettingRow>, StoreError>,
    },
}

impl Store {
    /// `yard job end`: the job started under `key` ends with `outcome` and
    /// `form`, checked against its node's form. `token_job` is the job the
    /// caller's token names. Refused, with one line per fault, for a token
    /// that names no job or another one, a job that is not `lane`'s, one
    /// that has ended without a recorded handoff, one whose verdict
    /// [`Store::close_verdict`] closed, and a form that does not pass. On the
    /// first success the form, every string leak-scanned, is stored in
    /// `handoffs` and `job.ended` is appended, in one transaction. An identical
    /// repeat for the same job, outcome and leak-scanned JSON form returns the
    /// recorded handoff without appending an event; a different outcome or form
    /// is refused. A questions form is held to `limit`; when that was not
    /// worked out from the settings this transaction reads, nothing is written
    /// and the settings are handed back.
    pub fn end_job_within(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
        limit: &SplitLimit,
    ) -> Result<JobEnd, StoreError> {
        self.end_job_within_scrub(lane, token_job, key, outcome, form_text, limit, &|form| {
            Ok(form.to_owned())
        })
    }

    /// As `end_job_within`, with an authenticated, in-memory scrub of a
    /// denied handoff before it is recorded. The callback must fail closed.
    #[allow(clippy::too_many_arguments)] // Mirrors end_job_within and adds its scrub callback.
    pub fn end_job_within_scrub(
        &self,
        lane: TicketId,
        token_job: Option<&str>,
        key: &str,
        outcome: &str,
        form_text: &str,
        limit: &SplitLimit,
        scrub: &dyn Fn(&str) -> Result<String, StoreError>,
    ) -> Result<JobEnd, StoreError> {
        let refuse = |reason: String| StoreError::Refused {
            ticket: lane,
            reason,
        };
        match token_job {
            Some(own) if own == key => {}
            Some(own) => {
                return Err(refuse(format!(
                    "this token is job {own}'s, not job {key}'s: a job ends only itself"
                )));
            }
            None => {
                return Err(refuse(
                    "this token names no job: only the job's own token ends it".to_string(),
                ));
            }
        }
        let tx = self.transaction()?;
        type Found = (i64, TicketId, String, Option<String>, Option<String>, i64);
        let found: Option<Found> = self
            .conn
            .query_row(
                "SELECT jobs.id, runs.ticket_id, jobs.kind, jobs.state, jobs.node, jobs.started_at
                 FROM jobs JOIN runs ON runs.id = jobs.run_id WHERE jobs.key = ?1",
                [key],
                |row| {
                    Ok((
                        row.get(0)?,
                        TicketId(row.get(1)?),
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((job, ticket, kind, state, recorded, started_at)) = found else {
            return Err(refuse(format!("no job is named {key}")));
        };
        if ticket != lane {
            return Err(refuse(format!(
                "job {key} is {ticket}'s, not this lane's ({lane})"
            )));
        }
        if let Some(handoff) = self.handoff(JobId(job))? {
            let given = serde_json::from_str::<Value>(form_text)
                .ok()
                .map(joined_form);
            let direct = given.clone().map(|form| self.scanned(form)).transpose()?;
            if handoff.outcome == outcome && direct.as_ref() == Some(&handoff.form) {
                return Ok(JobEnd::Ended(handoff));
            }
            // A retry of a denied handoff may contain a secret that the first
            // recording removed. Compare its scrubbed form while the original
            // supervisor is still available; never guess after it is gone.
            if handoff.outcome == "blocked"
                && outcome == "blocked"
                && handoff.form["blocked"]["kind"] == "denied"
                && let Some(given) = given
                    .as_ref()
                    .filter(|form| form["blocked"]["kind"] == "denied")
            {
                let clean = scrub(&given.to_string())?;
                let clean = serde_json::from_str::<Value>(&clean)
                    .ok()
                    .map(|form| self.scanned(form))
                    .transpose()?;
                if clean.as_ref() == Some(&handoff.form) {
                    return Ok(JobEnd::Ended(handoff));
                }
            }
            return Err(refuse(format!(
                "job {key} already recorded its result: a different result cannot replace it"
            )));
        }
        if state.is_some() {
            return Err(refuse(format!("job {key} has ended")));
        }
        if self.verdict_closed(JobId(job))? {
            return Err(refuse(format!(
                "job {key} lost Fiber's hub: a verdict it gives now is not taken"
            )));
        }
        let kind: JobKind = serde_json::from_value(Value::String(kind))?;
        // A check repair or a merge repair runs as a build or fix job: the
        // conductor records its node when it starts it.
        let node = match recorded.as_deref().and_then(form) {
            Some(form) => form.name,
            None => match node_of(kind) {
                Some(node) => node,
                None => return Err(refuse(format!("a {kind} job does not end with a form"))),
            },
        };
        // A job node's configured form: the form its fields are checked
        // against; the handoff is kept under the job's own node.
        let configured = recorded
            .as_deref()
            .and_then(|recorded| recorded.strip_prefix(CONFIGURED_FORM))
            .and_then(|name| self.forms.get(name).map(|spec| configured_form(name, spec)));
        if outcome == "blocked"
            && !matches!(kind, JobKind::Build | JobKind::Fix)
            && serde_json::from_str::<Value>(form_text)
                .ok()
                .is_some_and(|form| form["blocked"]["kind"] == "unfinished")
        {
            return self.refused_form(
                tx,
                lane,
                job,
                node,
                "`blocked.kind`: must be one of denied, environment, flake, main_red, other"
                    .to_string(),
            );
        }
        let unreproduced = outcome == "done"
            && matches!(kind, JobKind::Build | JobKind::Fix)
            && self.unreproduced(ticket)?;
        let form = match configured {
            // The two fields such a build must give are taken by a
            // configured form that names neither.
            Some(mut shape) => {
                if unreproduced && node == "build" {
                    let own = form(node).map(|form| form.fields).unwrap_or_default();
                    for field in own {
                        if FAILING_TEST.contains(&field.name)
                            && !shape.fields.iter().any(|has| has.name == field.name)
                        {
                            shape.fields.push(field);
                        }
                    }
                }
                validate_against(shape, node, outcome, form_text)
            }
            None => validate(node, outcome, form_text),
        }
        .map_err(|faults| faults.join("\n"));
        let form = match form {
            Ok(form) => form,
            Err(faults) => return self.refused_form(tx, lane, job, node, faults),
        };
        // A reviewer's findings, and its outcome against them. A verify names
        // the findings it was started with, one settled since included: its
        // start records them, and the column's migration did for one then in
        // flight. One with none recorded is read against those open now.
        let sent: Vec<_> = match node {
            "verify" => match self.job_sent(JobId(job))? {
                Some(sent) => sent,
                None => self
                    .open_findings(ticket)?
                    .into_iter()
                    .map(|finding| finding.id)
                    .collect(),
            },
            _ => Vec::new(),
        };
        let mut faults = super::reviewer_forms::faults(node, outcome, &form, &sent);
        if unreproduced {
            faults.extend(unreproduced_faults(node, &form));
        }
        if node == "questions" && outcome == "done" {
            let repo = self.ticket(ticket)?.repo;
            let lines = match self.split_limit(&repo, limit) {
                Ok(lines) => lines,
                Err(settings) => return Ok(JobEnd::NeedsSplitLimit { repo, settings }),
            };
            faults.extend(super::split_faults(&form, lines, self.is_slice(ticket)?));
        }
        if !faults.is_empty() {
            return self.refused_form(tx, lane, job, node, faults.join("\n"));
        }
        if outcome == "blocked"
            && matches!(kind, JobKind::Build | JobKind::Fix)
            && form["blocked"]["kind"] == "unfinished"
            && self.now().0.saturating_sub(started_at) < 45 * 60 * 1000
        {
            let refusals: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM events WHERE ticket_id = ?1 AND name = 'job.form_refused'
                 AND json_extract(payload, '$.job') = ?2
                 AND json_extract(payload, '$.rule') = 'early_unfinished'",
                params![ticket.0, job],
                |row| row.get(0),
            )?;
            if refusals < 2 {
                self.append_event(
                    lane,
                    "job.form_refused",
                    &json!({
                        "job": job, "node": node, "rule": "early_unfinished"
                    }),
                )?;
                tx.commit()?;
                return Err(refuse("Nothing is stopping you. There is no pass or turn limit; carry on with what is left, then end done.".to_string()));
            }
        }
        let form = if outcome == "blocked" && form["blocked"]["kind"] == "denied" {
            let clean = scrub(&form.to_string())?;
            serde_json::from_str::<Value>(&clean)
                .map_err(|_| refuse("the supervisor returned an invalid scrubbed handoff".into()))?
        } else {
            form
        };
        let handoff = self.insert_handoff(JobId(job), ticket, node, outcome, &form)?;
        self.append_event(
            ticket,
            JOB_ENDED,
            &json!({"job": job, "outcome": outcome, "handoff": handoff.id}),
        )?;
        tx.commit()?;
        Ok(JobEnd::Ended(handoff))
    }

    /// Whether the ticket's standing diagnosis found a cause and reproduced
    /// nothing: one run again, waiting on a capture or from before the
    /// ticket was reopened stands no more.
    fn unreproduced(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let verdict: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT CASE name WHEN 'diagnose.done' THEN json_extract(payload, '$.verdict') END
                 FROM events
                 WHERE ticket_id = ?1 AND name IN
                     ('diagnose.done', 'diagnose.again', 'capture.filed', 'ticket.reopened')
                 ORDER BY seq DESC LIMIT 1",
                [ticket.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(verdict.flatten().as_deref() == Some(UNREPRODUCED))
    }

    /// Refuse a form: the refusal is kept as a `job.form_refused` event, which
    /// the pipeline measures count (pipeline.md section 6), and is returned.
    fn refused_form<T>(
        &self,
        tx: impl Drop,
        lane: TicketId,
        job: i64,
        node: &str,
        reason: String,
    ) -> Result<T, StoreError> {
        // The refusal rolls back what the transaction did; the event is kept.
        drop(tx);
        self.append_event(lane, "job.form_refused", &json!({"job": job, "node": node}))?;
        Err(StoreError::Refused {
            ticket: lane,
            reason,
        })
    }

    /// Whether the job started under `key` exists and has not ended: what
    /// keeps a reviewer job's token alive.
    pub fn job_running(&self, key: &str) -> Result<bool, StoreError> {
        let state: Option<Option<String>> = self
            .conn
            .query_row("SELECT state FROM jobs WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(matches!(state, Some(None)))
    }

    /// Store a handoff with no check of its form, every string in it
    /// leak-scanned: what `yard job end` stores once its form passes, and
    /// the conductor's own row for a job that gave its result as text.
    pub fn insert_handoff(
        &self,
        job: JobId,
        ticket: TicketId,
        node: &str,
        outcome: &str,
        form: &Value,
    ) -> Result<Handoff, StoreError> {
        let form = &self.scanned(form.clone())?;
        let at = self.now();
        let id = self.conn.query_row(
            "INSERT INTO handoffs (job, ticket, node, outcome, form, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id",
            params![job.0, ticket.0, node, outcome, form.to_string(), at.0],
            |row| row.get(0),
        )?;
        Ok(Handoff {
            id,
            job,
            ticket,
            node: node.to_string(),
            outcome: outcome.to_string(),
            form: form.clone(),
            at,
        })
    }

    /// The handoff `job` recorded, when it recorded one.
    pub fn handoff(&self, job: JobId) -> Result<Option<Handoff>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {HANDOFF_COLUMNS} FROM handoffs WHERE job = ?1"),
                [job.0],
                handoff_from,
            )
            .optional()?)
    }

    /// The handoffs of the ticket's `fix_ci` rounds, in the order the rounds
    /// ended: of each `fix.done` that names `node`, each suspected flake and
    /// each blocked job. No event is loaded.
    pub fn fix_ci_handoffs(
        &self,
        ticket: TicketId,
        node: &str,
    ) -> Result<Vec<Handoff>, StoreError> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT {HANDOFF_COLUMNS} FROM (
                 SELECT h.*, (SELECT MIN(e.seq) FROM events e INDEXED BY events_key_job
                     WHERE e.ticket_id = h.ticket
                     AND json_extract(e.payload, '$.job') = h.job
                     AND (e.name IN ('fix_ci.flake', 'fix_ci.blocked')
                          OR (e.name = 'fix.done'
                              AND json_extract(e.payload, '$.node') = ?2))) AS ended
                 FROM handoffs h WHERE h.ticket = ?1)
             WHERE ended IS NOT NULL ORDER BY ended"
        ))?;
        let rows = statement.query_map(params![ticket.0, node], handoff_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The ticket's newest handoff from a `build`, `fix` or `repair` node
    /// that ended `done` and whose job did not then fail: the one the PR's
    /// description is built from.
    pub fn newest_author_handoff(&self, ticket: TicketId) -> Result<Option<Handoff>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE ticket = ?1 AND outcome = 'done'
                       AND node IN ('build', 'fix', 'repair')
                       AND job NOT IN (SELECT id FROM jobs WHERE state = 'failed')
                     ORDER BY id DESC LIMIT 1"
                ),
                [ticket.0],
                handoff_from,
            )
            .optional()?)
    }

    /// Every handoff [`Store::newest_author_handoff`] has chosen from, in
    /// no particular order.
    pub fn author_handoffs(&self, ticket: TicketId) -> Result<Vec<Handoff>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {HANDOFF_COLUMNS} FROM handoffs
             WHERE ticket = ?1 AND outcome = 'done'
               AND node IN ('build', 'fix', 'repair')
               AND job NOT IN (SELECT id FROM jobs WHERE state = 'failed')"
        ))?;
        let rows = statement.query_map([ticket.0], handoff_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The newest `done` handoff of a build whose job did not fail.
    pub fn newest_build_handoff(&self, ticket: TicketId) -> Result<Option<Handoff>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE ticket = ?1 AND outcome = 'done' AND node = 'build'
                       AND job NOT IN (SELECT id FROM jobs WHERE state = 'failed')
                     ORDER BY id DESC LIMIT 1"
                ),
                [ticket.0],
                handoff_from,
            )
            .optional()?)
    }

    /// The fields a handoff's configured form marks for the reviewer, when
    /// its job's node named a `[forms.<name>]` that config still holds.
    pub fn configured_reviewer_fields(&self, handoff: &Handoff) -> Option<Vec<String>> {
        self.configured_fields(handoff, "reviewer")
    }

    /// The fields a handoff's configured form marks for `reader`, when its
    /// job's node named a `[forms.<name>]` that config still holds.
    pub fn configured_fields(&self, handoff: &Handoff, reader: &str) -> Option<Vec<String>> {
        let recorded: Option<String> = self
            .conn
            .query_row(
                "SELECT node FROM jobs WHERE id = ?1",
                [handoff.job.0],
                |row| row.get(0),
            )
            .optional()
            .ok()??;
        let spec = self.forms.get(recorded?.strip_prefix(CONFIGURED_FORM)?)?;
        Some(
            spec.iter()
                .filter(|(_, field)| field.readers.iter().any(|r| r == reader))
                .map(|(name, _)| name.clone())
                .collect(),
        )
    }

    /// The ticket's newest handoff from `node` that ended `done`.
    pub fn newest_done(&self, ticket: TicketId, node: &str) -> Result<Option<Handoff>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE ticket = ?1 AND node = ?2 AND outcome = 'done'
                     ORDER BY id DESC LIMIT 1"
                ),
                params![ticket.0, node],
                handoff_from,
            )
            .optional()?)
    }

    /// The ticket's newest handoff that ended `question`: the question a
    /// `question` park holds and is routed by.
    pub fn newest_question(&self, ticket: TicketId) -> Result<Option<Handoff>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE ticket = ?1 AND outcome = 'question'
                     ORDER BY id DESC LIMIT 1"
                ),
                [ticket.0],
                handoff_from,
            )
            .optional()?)
    }

    /// The ticket's newest handoff from a `node` node that ended `done`.
    /// The newest handoff of each of [`SESSION_NODES`] on `ticket`, whatever
    /// its outcome, oldest first.
    pub fn newest_session_handoffs(&self, ticket: TicketId) -> Result<Vec<Handoff>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {HANDOFF_COLUMNS} FROM handoffs
             WHERE id IN (SELECT MAX(id) FROM handoffs WHERE ticket = ?1 GROUP BY node)
               AND node IN ({})
             ORDER BY id",
            SESSION_NODES
                .iter()
                .map(|node| format!("'{node}'"))
                .collect::<Vec<_>>()
                .join(", ")
        ))?;
        let rows = statement.query_map([ticket.0], handoff_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn newest_handoff_of(
        &self,
        ticket: TicketId,
        node: &str,
    ) -> Result<Option<Handoff>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {HANDOFF_COLUMNS} FROM handoffs
                     WHERE ticket = ?1 AND outcome = 'done' AND node = ?2
                     ORDER BY id DESC LIMIT 1"
                ),
                params![ticket.0, node],
                handoff_from,
            )
            .optional()?)
    }

    /// `value` with every string in it as the leak scan leaves it.
    fn scanned(&self, value: Value) -> Result<Value, StoreError> {
        Ok(match value {
            Value::String(text) => Value::String(self.redacted(&text)?),
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.scanned(item))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, item)| Ok((self.redacted(&key)?, self.scanned(item)?)))
                    .collect::<Result<_, StoreError>>()?,
            ),
            other => other,
        })
    }
}

#[cfg(test)]
mod sent_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::{store, ticket};
    use crate::values::redact::Known;

    const GOOD: &str = r#"{
        "changed": "- A full widget refuses a fourth item.",
        "check": "- `cargo test widget_full`: 1 test passes",
        "left_out": "",
        "weakened": "none",
        "state": "done"
    }"#;

    /// A build job of a fresh ticket, still running: its ticket and key.
    fn running(store: &Store, title: &str) -> (TicketId, JobId, String) {
        let id = ticket(store, title, &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        let job = store.new_job(run, id, JobKind::Build).unwrap();
        (id, job.id, job.key)
    }

    fn refusal(result: Result<Handoff, StoreError>) -> String {
        match result {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn fresh_session_receives_the_latest_question_pass_state() {
        let (store, _) = store();
        let ticket = ticket(&store, "work", &[]).id;
        let run = store.start_run(ticket, "test-host").unwrap();
        let first = store.new_job(run, ticket, JobKind::Questions).unwrap();
        let latest = store.new_job(run, ticket, JobKind::Questions).unwrap();
        store
            .insert_handoff(
                first.id,
                ticket,
                "questions",
                "done",
                &json!({"questions": [], "state": "old document"}),
            )
            .unwrap();
        store
            .insert_handoff(latest.id, ticket, "questions", "done", &json!({"questions": [], "state": "Update docs/design/widget.md for the new behaviour"}))
            .unwrap();

        let handoffs = store.newest_session_handoffs(ticket).unwrap();
        assert_eq!(handoffs.len(), 1);
        assert_eq!(handoffs[0].job, latest.id);
        let brief = earlier_handoffs_section(&handoffs, "the session expired");
        assert!(brief.contains("### questions"), "{brief}");
        assert!(
            brief.contains("Update docs/design/widget.md for the new behaviour"),
            "{brief}"
        );
        assert!(!brief.contains("old document"), "{brief}");
    }

    #[test]
    fn a_valid_form_is_stored_and_job_ended_appended() {
        let (store, _) = store();
        let (ticket, job, key) = running(&store, "work");

        let handoff = store
            .end_job_with_form(ticket, Some(&key), &key, "done", GOOD)
            .unwrap();

        assert_eq!(handoff.node, "build");
        assert_eq!(handoff.outcome, "done");
        assert_eq!(store.handoff(job).unwrap(), Some(handoff.clone()));
        assert_eq!(
            store.newest_author_handoff(ticket).unwrap(),
            Some(handoff.clone())
        );
        let events = store.events(ticket).unwrap();
        let ended = events.iter().find(|row| row.name == JOB_ENDED).unwrap();
        assert_eq!(
            ended.payload,
            json!({"job": job.0, "outcome": "done", "handoff": handoff.id})
        );
    }

    #[test]
    fn denied_handoff_is_scrubbed_only_after_auth_and_can_be_retried() {
        use std::cell::Cell;
        let (store, _) = store();
        let (ticket, job, key) = running(&store, "work");
        let secret = "a-job-specific-secret";
        let form = json!({"blocked": {"kind":"denied", "details":"guard refused", "command": format!("echo {secret}"), "cwd":".", "refused":"refused"}, "summary":"A guard refused the command"}).to_string();
        let calls = Cell::new(0);
        let scrub = |text: &str| {
            calls.set(calls.get() + 1);
            Ok(text.replace(secret, "[removed:secret]"))
        };
        assert!(
            store
                .end_job_within_scrub(
                    ticket,
                    Some("another-job"),
                    &key,
                    "blocked",
                    &form,
                    &SplitLimit::Held,
                    &scrub
                )
                .is_err()
        );
        assert_eq!(calls.get(), 0);
        let unavailable = |_: &str| {
            Err(StoreError::Refused {
                ticket,
                reason: "supervisor unavailable".into(),
            })
        };
        assert!(
            store
                .end_job_within_scrub(
                    ticket,
                    Some(&key),
                    &key,
                    "blocked",
                    &form,
                    &SplitLimit::Held,
                    &unavailable
                )
                .is_err()
        );
        assert!(store.handoff(job).unwrap().is_none());
        let first = store
            .end_job_within_scrub(
                ticket,
                Some(&key),
                &key,
                "blocked",
                &form,
                &SplitLimit::Held,
                &scrub,
            )
            .unwrap();
        let JobEnd::Ended(first) = first else {
            panic!("handoff not recorded")
        };
        assert!(!first.form.to_string().contains(secret));
        assert!(
            !store
                .handoff(job)
                .unwrap()
                .unwrap()
                .form
                .to_string()
                .contains(secret)
        );
        let again = store
            .end_job_within_scrub(
                ticket,
                Some(&key),
                &key,
                "blocked",
                &form,
                &SplitLimit::Held,
                &scrub,
            )
            .unwrap();
        let JobEnd::Ended(again) = again else {
            panic!("retry not recorded")
        };
        assert_eq!(first, again);
        assert_eq!(calls.get(), 2);
    }

    /// t-2520: a list in a job end's author fields is stored as its joined
    /// string, and the same list sent again is the same result.
    #[test]
    fn a_list_form_is_stored_joined_and_its_retry_is_the_same_result() {
        let (store, _) = store();
        let (ticket, job, key) = running(&store, "work");
        let mut form: Value = serde_json::from_str(GOOD).unwrap();
        form["rejected"] = json!(["a retry loop", "a lock"]);
        let form = form.to_string();

        let handoff = store
            .end_job_with_form(ticket, Some(&key), &key, "done", &form)
            .unwrap();

        assert_eq!(handoff.form["rejected"], json!("a retry loop\na lock"));
        assert_eq!(store.handoff(job).unwrap(), Some(handoff.clone()));
        let again = store
            .end_job_with_form(ticket, Some(&key), &key, "done", &form)
            .unwrap();
        assert_eq!(again, handoff);
    }

    #[test]
    fn a_done_whose_job_then_failed_is_not_the_pr_s_handoff() {
        let (store, _) = store();
        let (ticket, job, key) = running(&store, "work");
        store
            .end_job_with_form(ticket, Some(&key), &key, "done", GOOD)
            .unwrap();
        store
            .finish_job(job, crate::values::runner::JobState::Failed, "log", None)
            .unwrap();

        assert_eq!(store.newest_author_handoff(ticket).unwrap(), None);
    }

    #[test]
    fn identical_job_end_returns_the_recorded_handoff() {
        let (store, _) = store();
        let (ticket, _, key) = running(&store, "work");
        let first = store
            .end_job_with_form(ticket, Some(&key), &key, "done", GOOD)
            .unwrap();
        let second = store
            .end_job_with_form(ticket, Some(&key), &key, "done", GOOD)
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(
            store
                .events(ticket)
                .unwrap()
                .iter()
                .filter(|row| row.name == JOB_ENDED)
                .count(),
            1
        );
    }

    #[test]
    fn identical_redacted_job_end_returns_the_recorded_handoff_without_writes() {
        let (store, _) = store();
        let store = store.with_redactor(Known::new(
            vec!["ghp_loadedsecret1234".to_string()],
            None,
            vec!["lane-host".to_string()],
        ));
        let (ticket, job, key) = running(&store, "work");
        let form = r#"{
            "changed": "- Used ghp_loadedsecret1234 on lane-host",
            "check": "- read /Users/someone/notes",
            "left_out": "", "weakened": "none",
            "traps": "read /work/t-123/notes"
        }"#;
        let first = store
            .end_job_with_form(ticket, Some(&key), &key, "done", form)
            .unwrap();
        assert_eq!(first.text("changed"), "- Used [secret removed] on [host]");
        assert_eq!(first.text("check"), "- read ~/notes");
        assert_ne!(first.form, serde_json::from_str::<Value>(form).unwrap());
        let writes = || {
            store
                .conn
                .query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        let before = writes();
        let second = store
            .end_job_with_form(ticket, Some(&key), &key, "done", form)
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(writes(), before, "a repeat must write nothing");
        assert_eq!(store.handoff(job).unwrap(), Some(first));
        assert_eq!(
            store
                .events(ticket)
                .unwrap()
                .iter()
                .filter(|row| row.name == JOB_ENDED)
                .count(),
            1
        );
    }

    #[test]
    fn a_second_call_is_refused() {
        let (store, _) = store();
        let (ticket, _, key) = running(&store, "work");
        store
            .end_job_with_form(ticket, Some(&key), &key, "done", GOOD)
            .unwrap();

        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "question", GOOD));
        assert!(reason.contains("already recorded"), "{reason}");
        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "done", "{}"));
        assert!(reason.contains("already recorded"), "{reason}");
        let ended = store.events(ticket).unwrap();
        assert_eq!(ended.iter().filter(|row| row.name == JOB_ENDED).count(), 1);
    }

    #[test]
    fn another_lanes_job_and_an_ended_job_are_refused() {
        let (store, _) = store();
        let (mine, job, key) = running(&store, "mine");
        let (other, _, _) = running(&store, "other");

        let reason = refusal(store.end_job_with_form(other, Some(&key), &key, "done", GOOD));
        assert!(reason.contains("not this lane's"), "{reason}");

        store
            .finish_job(job, crate::values::runner::JobState::Failed, "log", None)
            .unwrap();
        let reason = refusal(store.end_job_with_form(mine, Some(&key), &key, "done", GOOD));
        assert!(reason.contains("has ended"), "{reason}");
        assert_eq!(store.handoff(job).unwrap(), None);
    }

    #[test]
    fn each_refusal_names_its_field() {
        let cases = [
            (
                "done",
                r#"{"check": "x", "left_out": "", "weakened": "none"}"#,
                "`changed`: required with outcome done",
            ),
            (
                "done",
                r#"{"changed": "1\n2\n3\n4\n5\n6\n7", "check": "x", "left_out": "", "weakened": "none"}"#,
                "`changed`: 7 lines, at most 5",
            ),
            (
                "done",
                r#"{"changed": "x", "check": ["x"], "left_out": "", "weakened": "none"}"#,
                "`check`: must be a string",
            ),
            (
                "done",
                r#"{"changed": "x", "check": "x", "left_out": "", "weakened": " "}"#,
                "`weakened`: empty",
            ),
            (
                "done",
                r#"{"changed": "x", "check": "x", "weakened": "none"}"#,
                "`left_out`: required with outcome done",
            ),
            (
                "done",
                r#"{"changed": "x", "check": "x", "left_out": "", "weakened": "none", "mood": "good"}"#,
                "`mood`: not a field of the build form",
            ),
            (
                "question",
                r#"{"question": "Which way?", "kind": "legal"}"#,
                "`kind`: must be one of design, process, tools",
            ),
            (
                "question",
                r#"{"question": "Which way?", "kind": "design"}"#,
                "`checked`: required with outcome question",
            ),
            (
                "blocked",
                r#"{"blocked": {"kind": "tired", "details": "x"}}"#,
                "`blocked.kind`: must be one of denied, environment, flake, main_red, other, unfinished",
            ),
            (
                "blocked",
                r#"{"blocked": {"kind": "denied"}}"#,
                "`blocked.details`: required, a string",
            ),
            (
                "blocked",
                r#"{"blocked": {"kind": "denied", "details": "x", "command": "rm"}}"#,
                "`blocked.cwd`: required with kind denied, a string",
            ),
            (
                "blocked",
                r#"{"blocked": {"kind": "denied", "details": "x", "command": "rm", "cwd": "/w"}}"#,
                "`blocked.refused`: required with kind denied, a string",
            ),
            (
                "approved",
                GOOD,
                "outcome `approved`: the build form ends with done, question, blocked",
            ),
        ];
        for (outcome, form, fault) in cases {
            let (store, _) = store();
            let (ticket, job, key) = running(&store, "work");
            let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, outcome, form));
            assert!(
                reason.lines().any(|line| line == fault),
                "{fault}: {reason}"
            );
            assert_eq!(store.handoff(job).unwrap(), None);
        }
    }

    #[test]
    fn early_unfinished_build_is_refused() {
        let (store, _) = store();
        let (ticket, key) = running_of(&store, JobKind::Build);
        let form = r#"{"blocked":{"kind":"unfinished","details":"Done: one part. Left: tests."},"summary":"Work remains"}"#;
        let result = store.end_job_with_form(ticket, Some(&key), &key, "blocked", form);
        assert!(
            result.is_err(),
            "early unfinished result was accepted: {result:?}"
        );
    }

    #[test]
    fn unfinished_is_only_accepted_from_build_and_fix_jobs() {
        let form = r#"{"blocked":{"kind":"unfinished","details":"Done: one part. Left: tests."},"summary":"Work remains"}"#;
        for kind in [JobKind::Build, JobKind::Fix] {
            let (store, _) = store();
            let (ticket, key) = running_of(&store, kind);
            let invalid = r#"{"blocked":{"kind":"unfinished"},"summary":"Work remains"}"#;
            assert!(
                store
                    .end_job_with_form(ticket, Some(&key), &key, "blocked", invalid)
                    .is_err()
            );
            for _ in 0..2 {
                let reason =
                    refusal(store.end_job_with_form(ticket, Some(&key), &key, "blocked", form));
                assert!(reason.contains("no pass or turn limit"), "{reason}");
                assert!(reason.contains("carry on with what is left"), "{reason}");
                assert!(store.job_running(&key).unwrap());
            }
            assert!(
                store
                    .end_job_with_form(ticket, Some(&key), &key, "blocked", form)
                    .is_ok(),
                "{kind}"
            );
            let run = store.start_run(ticket, "test-host").unwrap();
            let next_key = store.new_job(run, ticket, kind).unwrap().key;
            assert!(
                store
                    .end_job_with_form(ticket, Some(&next_key), &next_key, "blocked", form)
                    .is_err()
            );
        }
        let (store, _) = store();
        let (ticket, key) = running_of(&store, JobKind::Review);
        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "blocked", form));
        assert!(
            reason.contains(
                "`blocked.kind`: must be one of denied, environment, flake, main_red, other"
            ),
            "{reason}"
        );
    }

    #[test]
    fn unfinished_is_accepted_at_the_time_limit_and_other_stops_are_immediate() {
        let form =
            r#"{"blocked":{"kind":"unfinished","details":"work left"},"summary":"Work remains"}"#;
        for kind in [JobKind::Build, JobKind::Fix] {
            let (store, clock) = store();
            let (ticket, key) = running_of(&store, kind);
            clock.advance(std::time::Duration::from_secs(45 * 60 - 1));
            assert!(
                store
                    .end_job_with_form(ticket, Some(&key), &key, "blocked", form)
                    .is_err()
            );
            clock.advance(std::time::Duration::from_secs(1));
            assert!(
                store
                    .end_job_with_form(ticket, Some(&key), &key, "blocked", form)
                    .is_ok()
            );
            for blocked in [
                r#"{"kind":"environment","details":"disk full"}"#,
                r#"{"kind":"other","details":"cannot proceed"}"#,
                r#"{"kind":"denied","details":"refused","command":"test","cwd":".","refused":"no"}"#,
            ] {
                let (ticket, key) = running_of(&store, kind);
                let form = format!(r#"{{"blocked":{blocked},"summary":"Cannot proceed"}}"#);
                assert!(
                    store
                        .end_job_with_form(ticket, Some(&key), &key, "blocked", &form)
                        .is_ok(),
                    "{blocked}"
                );
            }
        }
    }

    #[test]
    fn a_form_over_16_kb_or_not_an_object_is_refused() {
        let (store, _) = store();
        let (ticket, _, key) = running(&store, "work");
        let big = format!(r#"{{"changed": "{}"}}"#, "x".repeat(MAX_FORM_BYTES));
        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "done", &big));
        assert!(reason.contains("at most 16384"), "{reason}");
        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "done", "[1]"));
        assert_eq!(reason, "the form is not a JSON object");
    }

    #[test]
    fn a_question_and_a_blocked_need_only_their_own_fields() {
        let (store, _) = store();
        let (ticket, _, key) = running(&store, "work");
        let question = r#"{"question": "A or B? A keeps the API.", "kind": "design",
                           "checked": "docs/spec.md 4.4", "summary": "which API to keep"}"#;
        assert!(
            store
                .end_job_with_form(ticket, Some(&key), &key, "question", question)
                .is_ok()
        );
        let (ticket, _, key) = running(&store, "other");
        let blocked = r#"{"blocked": {"kind": "denied", "details": "rm -rf target",
                          "command": "rm -rf target", "cwd": "/work/t-1",
                          "refused": "denied by the guard"},
                          "summary": "the guard refused rm -rf target"}"#;
        assert!(
            store
                .end_job_with_form(ticket, Some(&key), &key, "blocked", blocked)
                .is_ok()
        );
    }

    #[test]
    fn every_shipped_text_field_passes_the_leak_scan() {
        let (store, _) = store();
        let store = store.with_redactor(Known::new(
            vec!["ghp_loadedsecret1234".to_string()],
            None,
            vec!["lane-host".to_string()],
        ));
        let (ticket, job, key) = running(&store, "work");
        let form = r#"{
            "changed": "- Used ghp_loadedsecret1234 on lane-host",
            "check": "- read /Users/someone/notes",
            "left_out": "", "weakened": "none",
            "traps": "LANE-HOST is slow"
        }"#;
        store
            .end_job_with_form(ticket, Some(&key), &key, "done", form)
            .unwrap();
        let stored = store.handoff(job).unwrap().unwrap();
        assert_eq!(stored.text("changed"), "- Used [secret removed] on [host]");
        assert_eq!(stored.text("check"), "- read ~/notes");
        assert_eq!(stored.text("traps"), "[host] is slow");
    }

    #[test]
    fn a_token_naming_another_job_or_none_is_refused() {
        let (store, _) = store();
        let ticket = ticket(&store, "work", &[]).id;
        let run = store.start_run(ticket, "test-host").unwrap();
        let first = store.new_job(run, ticket, JobKind::Build).unwrap();
        let later = store.new_job(run, ticket, JobKind::Build).unwrap();

        // The first job's token, with the later job's key.
        let reason =
            refusal(store.end_job_with_form(ticket, Some(&first.key), &later.key, "done", GOOD));
        assert!(reason.contains("a job ends only itself"), "{reason}");
        let reason = refusal(store.end_job_with_form(ticket, None, &later.key, "done", GOOD));
        assert!(reason.contains("names no job"), "{reason}");
        assert_eq!(store.handoff(first.id).unwrap(), None);
        assert_eq!(store.handoff(later.id).unwrap(), None);
    }

    #[test]
    fn a_known_token_as_a_key_inside_a_json_field_is_scanned() {
        let (store, _) = store();
        let store = store.with_redactor(Known::new(
            vec!["ghp_loadedsecret1234".to_string()],
            None,
            Vec::new(),
        ));
        let (ticket, job, _) = running(&store, "work");
        let form = json!({"evidence": {"ghp_loadedsecret1234": ["ghp_loadedsecret1234"]}});
        store
            .insert_handoff(job, ticket, "fix", "done", &form)
            .unwrap();
        let stored = store.handoff(job).unwrap().unwrap().form.to_string();
        assert!(!stored.contains("ghp_loadedsecret1234"), "{stored}");
        assert!(stored.contains("[secret removed]"), "{stored}");
    }

    /// P4: a reviewer is sent the four PR fields and a bug's diagnosis, and
    /// not a byte of the author's reasoning.
    #[test]
    fn reviewer_claims_hold_the_pr_fields_and_never_the_reasoning() {
        let handoff = |node: &str, form: Value| Handoff {
            id: 1,
            job: JobId(1),
            ticket: TicketId(1),
            node: node.to_string(),
            outcome: "done".to_string(),
            form,
            at: Timestamp(0),
        };
        let reasoning = json!({
            "approach": "APPROACH-x", "rejected": "REJECTED-x",
            "traps": "TRAPS-x", "state": "STATE-x",
        });
        let mut build = json!({
            "changed": "CHANGED-x", "check": "CHECK-x", "left_out": "", "weakened": "none",
        });
        let mut diagnose = json!({
            "symptoms": "SYMPTOMS-x", "cause": "CAUSE-x", "verdict": "VERDICT-x",
            "reproduce": "REPRODUCE-x",
        });
        for (field, value) in reasoning.as_object().unwrap() {
            build[field] = value.clone();
            diagnose[field] = value.clone();
        }
        let text = reviewer_claims(
            Some(&handoff("build", build)),
            Some(&handoff("diagnose", diagnose)),
            &|_| None,
        );
        for claim in [
            "CHANGED-x",
            "CHECK-x",
            "### `left_out`\n\n(empty)",
            "### `weakened`\n\nnone",
        ] {
            assert!(text.contains(claim), "{claim}: {text}");
        }
        for claim in ["SYMPTOMS-x", "CAUSE-x", "VERDICT-x"] {
            assert!(text.contains(claim), "{claim}: {text}");
        }
        for word in ["APPROACH", "REJECTED", "TRAPS", "STATE", "REPRODUCE"] {
            assert!(!text.contains(word), "{word}: {text}");
        }
        let none = reviewer_claims(None, None, &|_| None);
        assert!(none.contains("recorded no handoff"), "{none}");
    }

    /// A running job of `kind` of a fresh ticket: its ticket and key.
    fn running_of(store: &Store, kind: JobKind) -> (TicketId, String) {
        let id = ticket(store, "work", &[]).id;
        let run = store.start_run(id, "test-host").unwrap();
        (id, store.new_job(run, id, kind).unwrap().key)
    }

    /// The fault `form` gets from `node`'s form for `outcome`, one line each.
    fn faults(node: &str, outcome: &str, form: &Value) -> Vec<String> {
        validate(node, outcome, &form.to_string()).unwrap_err()
    }

    const BRANCH_FORM: &str = r#""changed": "x", "check": "x", "left_out": "", "weakened": "none""#;

    /// t-1237: a fix placed with no open findings has no `F-<id>` to key
    /// its evidence by, and its form takes no free evidence.
    #[test]
    fn a_fix_with_no_findings_records_free_evidence() {
        let form = format!(r#"{{{BRANCH_FORM}, "evidence": "20 runs: 20 passed"}}"#);
        let result = validate("fix", "done", &form);
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn a_fix_form_holds_claims_and_evidence_with_the_old_limits() {
        let good: Value = serde_json::from_str(&format!(
            r#"{{{BRANCH_FORM}, "claims": {{"F-3": {{"claim": "fixed", "line": "a.rs:9 t"}},
                "F-5": {{"claim": "cannot", "line": "it needs a database"}}}},
                "evidence": {{"F-5": "ran it 200 times: 200 passed"}}}}"#
        ))
        .unwrap();
        assert!(validate("fix", "done", &good.to_string()).is_ok());
        let long = (1..=21).map(|n| format!("line {n}")).collect::<Vec<_>>();
        let cases = [
            (
                json!({"claims": {"F-3": {"claim": "FIXED", "line": "x"}}}),
                "`claims.F-3.claim`: must be one of fixed, not_a_defect, cannot",
            ),
            (
                json!({"claims": {"F-3": {"claim": "fixed", "line": "one\ntwo"}}}),
                "`claims.F-3.line`: one line, not several",
            ),
            (
                json!({"claims": {"F-3": {"claim": "fixed"}}}),
                "`claims.F-3.line`: required, a string",
            ),
            (
                json!({"claims": {"3": {"claim": "fixed", "line": "x"}}}),
                "`claims.3`: not a finding: keys are `F-<id>`",
            ),
            (
                json!({"evidence": {"F-5": long.join("\n")}}),
                "`evidence.F-5`: 21 lines, at most 20",
            ),
            (json!({"evidence": {"F-5": " "}}), "`evidence.F-5`: empty"),
            (
                json!({"evidence": format!("x\n{}y", "\n".repeat(25))}),
                "`evidence`: 27 lines, at most 20",
            ),
            (
                json!({"evidence": format!("{}x", "\n".repeat(25))}),
                "`evidence`: 26 lines, at most 20",
            ),
            (
                json!({"evidence": ["ran it"]}),
                "`evidence`: must be an object, `{\"F-<id>\": \"...\"}`, or one text when you were sent no finding",
            ),
            (json!({"evidence": " \n "}), "`evidence`: empty"),
            (
                json!({"evidence": long.join("\n")}),
                "`evidence`: 21 lines, at most 20",
            ),
        ];
        for (extra, fault) in cases {
            let mut form = good.clone();
            for (key, value) in extra.as_object().unwrap() {
                form[key] = value.clone();
            }
            let found = faults("fix", "done", &form);
            assert!(found.iter().any(|line| line == fault), "{fault}: {found:?}");
        }
    }

    /// t-2520: a list of strings in `approach`, `rejected`, `traps` or
    /// `state` is stored as its items joined with newlines, and the limits
    /// apply to that string; any other list, or a list in another text
    /// field, is refused.
    #[test]
    fn a_list_of_strings_is_joined_in_the_four_author_fields() {
        let form = json!({
            "verdict": "not_found", "symptoms": "x", "ruled_out": ["the parser"],
            "rejected": ["a retry loop", "a lock"], "traps": ["the cache lies"],
            "state": [],
        });
        let stored = validate("diagnose", "done", &form.to_string()).unwrap();
        assert_eq!(stored["rejected"], json!("a retry loop\na lock"));
        assert_eq!(stored["traps"], json!("the cache lies"));
        assert_eq!(stored["state"], json!(""));
        let mut approach =
            json!({"changed": "x", "check": "x", "left_out": "", "weakened": "none"});
        let twenty: Vec<String> = (1..=20).map(|n| format!("step {n}")).collect();
        approach["approach"] = json!(twenty);
        assert!(validate("build", "done", &approach.to_string()).is_ok());
        let mut twenty_one = twenty.clone();
        twenty_one.push("step 21".to_string());
        approach["approach"] = json!(twenty_one);
        assert!(
            faults("build", "done", &approach)
                .iter()
                .any(|line| line == "`approach`: 21 lines, at most 20")
        );
        let mut numbered = form.clone();
        numbered["traps"] = json!(["the cache lies", 7]);
        assert!(
            faults("diagnose", "done", &numbered)
                .iter()
                .any(|line| line == "`traps`: must be a string")
        );
        let listed =
            json!({"changed": ["a", "b"], "check": "x", "left_out": "", "weakened": "none"});
        assert!(
            faults("build", "done", &listed)
                .iter()
                .any(|line| line == "`changed`: must be a string")
        );
    }

    #[test]
    fn a_diagnosis_form_needs_what_its_verdict_needs() {
        let confirmed = json!({
            "verdict": "confirmed", "symptoms": "drops the fourth item",
            "cause": "push ignores the check", "file": "src/widget.rs", "line": 42,
            "reproduce": {"test": "widget::drops", "command": null, "local": true, "ci_job": null},
        });
        assert!(validate("diagnose", "done", &confirmed.to_string()).is_ok());
        let not_found =
            json!({"verdict": "not_found", "symptoms": "x", "ruled_out": ["the parser"]});
        assert!(validate("diagnose", "done", &not_found.to_string()).is_ok());
        let mut written = confirmed.clone();
        written["reproduce"]["written"] = json!(true);
        assert!(validate("diagnose", "done", &written.to_string()).is_ok());
        let mut on_host = confirmed.clone();
        on_host["reproduce"]["local"] = json!(false);
        on_host["reproduce"]["host"] = json!("mac");
        assert!(validate("diagnose", "done", &on_host.to_string()).is_ok());
        let host_fault = "`reproduce.host`: only with `local: false` and no `ci_job`";
        let mut with_ci_job = on_host.clone();
        with_ci_job["reproduce"]["ci_job"] = json!("check-macos");
        let mut here = on_host.clone();
        here["reproduce"]["local"] = json!(true);
        for form in [with_ci_job, here] {
            assert!(faults("diagnose", "done", &form).contains(&host_fault.to_string()));
        }
        let without = |key: &str| {
            let mut form = confirmed.clone();
            form.as_object_mut().unwrap().remove(key);
            form
        };
        let cases = [
            (without("file"), "`file`: required with verdict confirmed"),
            (without("line"), "`line`: required with verdict confirmed"),
            (without("cause"), "`cause`: required with verdict confirmed"),
            (
                without("reproduce"),
                "`reproduce`: required with verdict confirmed",
            ),
            (
                json!({"verdict": "confirmed", "symptoms": "x", "cause": "y", "file": "a.rs",
                       "line": 1, "reproduce": {"test": null, "command": null, "local": true}}),
                "`reproduce`: gives no reproduction: `test` and `command` are both null",
            ),
            (
                json!({"verdict": "confirmed", "symptoms": "x", "cause": "y", "file": "a.rs",
                       "line": 1, "reproduce": {"test": "t"}}),
                "`reproduce.local`: required, true or false: whether it fails where the local check runs",
            ),
            (
                json!({"verdict": "confirmed", "symptoms": "x", "cause": "y", "file": "  ",
                       "line": 1, "reproduce": {"test": "t", "local": true}}),
                "`file`: empty",
            ),
            (
                json!({"verdict": "confirmed", "symptoms": "x", "cause": "y", "file": "a.rs",
                       "line": 1, "reproduce": {"test": "t", "command": "cargo test t",
                                                "local": true, "written": true}}),
                "`reproduce.command`: must be null with `written`: the test you wrote is the reproduction",
            ),
            (
                json!({"verdict": "confirmed", "symptoms": "x", "cause": "y", "file": "a.rs",
                       "line": 1, "reproduce": {"test": null, "command": "cargo test",
                                                "local": true, "written": true}}),
                "`reproduce.test`: required with `written`: the test you wrote",
            ),
            (
                json!({"verdict": "confirmed", "symptoms": "x", "cause": "y", "file": "a.rs",
                       "line": 1, "reproduce": {"test": "t", "local": true, "written": false}}),
                "`reproduce.written`: true, or absent",
            ),
            (
                json!({"verdict": "not_found", "symptoms": "x", "ruled_out": []}),
                "`ruled_out`: required with verdict not_found, at least one thing ruled out",
            ),
            (
                json!({"verdict": "CAUSE CONFIRMED", "symptoms": "x"}),
                "`verdict`: must be one of confirmed, not_found, unreproduced",
            ),
            (
                json!({"verdict": "not_found", "ruled_out": ["x"]}),
                "`symptoms`: required with outcome done",
            ),
        ];
        for (form, fault) in cases {
            let found = faults("diagnose", "done", &form);
            assert!(found.iter().any(|line| line == fault), "{fault}: {found:?}");
        }

        let unreproduced = json!({
            "verdict": "unreproduced", "symptoms": "drops the fourth item",
            "cause": "push ignores the check", "file": "src/widget.rs", "line": 42,
            "explains": "the check's result is dropped", "tried": ["four pushes: all kept"],
        });
        assert!(validate("diagnose", "done", &unreproduced.to_string()).is_ok());
        let with = |form: &Value, key: &str, value: Value| {
            let mut form = form.clone();
            form[key] = value;
            form
        };
        let list = "must be a list of strings, none blank";
        let mut cases = vec![
            (
                with(&unreproduced, "explains", json!(" ")),
                "`explains`: empty".to_string(),
            ),
            (
                with(&unreproduced, "cause", json!(" ")),
                "`cause`: empty".to_string(),
            ),
            (
                with(&unreproduced, "file", json!(" ")),
                "`file`: empty".to_string(),
            ),
            (
                with(&unreproduced, "tried", json!([])),
                "`tried`: needs at least one attempt to reproduce it".to_string(),
            ),
            (
                with(&unreproduced, "tried", json!([" "])),
                format!("`tried`: {list}"),
            ),
            (
                with(&unreproduced, "reproduce", confirmed["reproduce"].clone()),
                "`reproduce`: not with verdict unreproduced".to_string(),
            ),
            (
                with(&unreproduced, "ruled_out", json!(["the parser"])),
                "`ruled_out`: not with verdict unreproduced".to_string(),
            ),
        ];
        for key in ["cause", "file", "line", "explains", "tried"] {
            let mut form = unreproduced.clone();
            form.as_object_mut().unwrap().remove(key);
            cases.push((form, format!("`{key}`: required with verdict unreproduced")));
        }
        let mut form = unreproduced.clone();
        form.as_object_mut().unwrap().remove("symptoms");
        cases.push((form, "`symptoms`: required with outcome done".to_string()));
        for other in [&confirmed, &not_found] {
            for key in ["explains", "tried"] {
                cases.push((
                    with(other, key, unreproduced[key].clone()),
                    format!("`{key}`: only with verdict unreproduced"),
                ));
            }
        }
        for (form, fault) in cases {
            let found = faults("diagnose", "done", &form);
            assert!(found.contains(&fault), "{fault}: {found:?}");
        }
    }

    /// review-rounds.md, section 2e: on a bug never reproduced, a build that
    /// names no failing test is refused, under a configured form too, and so
    /// is an author's reason for having none. A new diagnosis lifts it.
    #[test]
    fn a_bug_never_reproduced_is_not_built_or_fixed_without_a_failing_test() {
        let (mut store, _) = store();
        let spec: crate::values::pipeline_load::FormSpec =
            toml::from_str("[summary]\nrequired = true\n").unwrap();
        store.forms.insert("short".to_string(), spec);
        let diagnosed = |ticket| {
            let payload = json!({
                "job": 1, "report": "d.md", "verdict": "unreproduced", "cause": "c",
                "file": "a.rs", "line": 1, "explains": "e", "tried": ["t"],
            });
            store
                .append_event(ticket, "diagnose.done", &payload)
                .unwrap();
        };
        let end = |ticket, key: &str, form: &Value| {
            store.end_job_with_form(ticket, Some(key), key, "done", &form.to_string())
        };
        let good: Value = serde_json::from_str(GOOD).unwrap();
        let named = |form: &Value| {
            let mut form = form.clone();
            form["failing_test"] = json!("widget::drops");
            form["failure_line"] = json!("left: 3, right: 4");
            form
        };
        let mut no_test = named(&good);
        no_test["left_out"] = json!("- Why no test: none can reach it.");

        let (ticket, key) = running_of(&store, JobKind::Build);
        diagnosed(ticket);
        let reason = refusal(end(ticket, &key, &good));
        assert!(reason.contains("`failing_test`: required"), "{reason}");
        assert!(reason.contains("`failure_line`: required"), "{reason}");
        let reason = refusal(end(ticket, &key, &no_test));
        assert!(reason.contains("`Why no test:` is not taken"), "{reason}");
        end(ticket, &key, &named(&good)).unwrap();

        let (ticket, key) = running_of(&store, JobKind::Build);
        let job = store.jobs(ticket).unwrap()[0].id;
        store.set_job_node(job, "form:short").unwrap();
        diagnosed(ticket);
        let short = json!({"summary": "ok"});
        let reason = refusal(end(ticket, &key, &short));
        assert!(reason.contains("`failing_test`: required"), "{reason}");
        end(ticket, &key, &named(&short)).unwrap();

        let (ticket, key) = running_of(&store, JobKind::Fix);
        diagnosed(ticket);
        no_test.as_object_mut().unwrap().remove("failing_test");
        no_test.as_object_mut().unwrap().remove("failure_line");
        let reason = refusal(end(ticket, &key, &no_test));
        assert!(reason.contains("`Why no test:` is not taken"), "{reason}");
        end(ticket, &key, &good).unwrap();

        let (ticket, key) = running_of(&store, JobKind::Build);
        diagnosed(ticket);
        store
            .append_event(ticket, "diagnose.again", &json!({"by": "surveyor"}))
            .unwrap();
        end(ticket, &key, &good).unwrap();
    }

    /// A plan ends done with its plan; a plan verify ends done with no
    /// findings or `findings` with at least one, as a verify does.
    #[test]
    fn plan_and_plan_verify_forms_hold_the_plan_and_the_findings() {
        assert!(validate("plan", "done", r#"{"plan": "Change a.rs; test it."}"#).is_ok());
        assert!(!faults("plan", "done", &json!({})).is_empty());
        assert!(validate("plan-verify", "done", "{}").is_ok());
        let back = json!({"findings": ["the plan names no test"]});
        assert!(validate("plan-verify", "findings", &back.to_string()).is_ok());
        let found = faults("plan-verify", "findings", &json!({"findings": []}));
        assert!(
            found.contains(&"`findings`: a findings end names at least one".to_string()),
            "{found:?}"
        );
        let found = faults("plan-verify", "done", &back);
        assert!(
            found
                .iter()
                .any(|line| line.contains("a done end names none")),
            "{found:?}"
        );
        // Through `yard job end`, the job's kind names the node.
        let (store, _) = store();
        let (ticket, key) = running_of(&store, JobKind::PlanVerify);
        let handoff = store
            .end_job_with_form(ticket, Some(&key), &key, "findings", &back.to_string())
            .unwrap();
        assert_eq!(handoff.node, "plan-verify");
    }

    #[test]
    fn a_question_pass_form_holds_a_list_and_a_description_word() {
        let good = json!({"questions": ["Refuse or drop?"], "description": "problem,after"});
        assert!(validate("questions", "done", &good.to_string()).is_ok());
        assert!(validate("questions", "done", r#"{"questions": []}"#).is_ok());
        let cases = [
            (json!({}), "`questions`: required with outcome done"),
            (
                json!({"questions": "none"}),
                "`questions`: must be a list of strings, none blank",
            ),
            (
                json!({"questions": [], "description": "fine"}),
                "`description`: must be one of ok, problem, after, problem,after",
            ),
        ];
        for (form, fault) in cases {
            let found = faults("questions", "done", &form);
            assert!(found.iter().any(|line| line == fault), "{fault}: {found:?}");
        }
    }

    /// Every author form ends with a question only with what was checked,
    /// and routes it by its kind.
    #[test]
    fn every_author_form_refuses_a_question_with_no_checked() {
        for node in ["build", "fix", "repair", "diagnose", "questions", "merge"] {
            let form = json!({"question": "A or B?", "kind": "design"});
            let found = faults(node, "question", &form);
            assert!(
                found
                    .iter()
                    .any(|line| line == "`checked`: required with outcome question"),
                "{node}: {found:?}"
            );
            let form = json!({"question": "A or B?", "kind": "design", "checked": "docs/a.md",
                              "summary": "A or B"});
            assert!(
                validate(node, "question", &form.to_string()).is_ok(),
                "{node}"
            );
        }
    }

    /// A check repair or a merge repair runs as a build or fix job: the node
    /// the conductor recorded on it picks its form.
    #[test]
    fn a_job_with_a_recorded_node_ends_with_that_nodes_form() {
        let (store, _) = store();
        let (ticket, key) = running_of(&store, JobKind::Fix);
        let job = store.jobs(ticket).unwrap()[0].id;
        store.set_job_node(job, "merge").unwrap();
        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "done", GOOD));
        assert!(
            reason.contains("`changed`: not a field of the merge form"),
            "{reason}"
        );
        let handoff = store
            .end_job_with_form(ticket, Some(&key), &key, "done", "{}")
            .unwrap();
        assert_eq!(handoff.node, "merge");
    }

    /// A job node's configured form checks the job's end: its required field
    /// is needed and its limit holds, and the shipped fields are no longer
    /// asked for.
    #[test]
    fn a_job_node_s_configured_form_is_what_its_end_is_checked_against() {
        let (mut store, _) = store();
        let spec: crate::values::pipeline_load::FormSpec =
            toml::from_str(
                "[summary]\nrequired = true\nmax_lines = 1\n[notes]\nmax_bytes = 5\n[traps]\nmax_lines = 1\n",
            )
            .unwrap();
        store.forms.insert("short".to_string(), spec);
        let (ticket, key) = running_of(&store, JobKind::Build);
        let job = store.jobs(ticket).unwrap()[0].id;
        store.set_job_node(job, "form:short").unwrap();
        // The shipped build fields are not the form's.
        let reason = refusal(store.end_job_with_form(ticket, Some(&key), &key, "done", GOOD));
        assert!(reason.contains("`changed`: not a field"), "{reason}");
        let reason = refusal(store.end_job_with_form(
            ticket,
            Some(&key),
            &key,
            "done",
            r#"{"notes": "too long"}"#,
        ));
        assert!(reason.contains("`summary`: required"), "{reason}");
        assert!(reason.contains("`notes`: 8 bytes, at most 5"), "{reason}");
        // A list in a configured `traps` is joined, and its limit applies to
        // the joined text (t-2520).
        let reason = refusal(store.end_job_with_form(
            ticket,
            Some(&key),
            &key,
            "done",
            r#"{"summary": "ok", "traps": ["one", "two"]}"#,
        ));
        assert!(reason.contains("`traps`: 2 lines, at most 1"), "{reason}");
        let handoff = store
            .end_job_with_form(
                ticket,
                Some(&key),
                &key,
                "done",
                r#"{"summary": "ok", "traps": ["one"]}"#,
            )
            .unwrap();
        assert_eq!(handoff.form["traps"], json!("one"));
    }

    /// A configured form's `pr` readers choose the fields a PR body gets.
    #[test]
    fn a_configured_form_s_pr_readers_choose_the_pr_fields() {
        let (mut store, _) = store();
        let spec: crate::values::pipeline_load::FormSpec =
            toml::from_str("[changed]\nreaders = [\"author\"]\n[check]\nreaders = [\"pr\"]\n")
                .unwrap();
        store.forms.insert("short".to_string(), spec);
        let (ticket, key) = running_of(&store, JobKind::Build);
        let job = store.jobs(ticket).unwrap()[0].id;
        store.set_job_node(job, "form:short").unwrap();
        let handoff = store
            .end_job_with_form(
                ticket,
                Some(&key),
                &key,
                "done",
                r#"{"changed": "CHANGED-x", "check": "CHECK-x"}"#,
            )
            .unwrap();
        assert_eq!(
            store.configured_fields(&handoff, "pr"),
            Some(vec!["check".to_string()])
        );
    }

    /// A handoff of a configured form is sent to a reviewer by that form's
    /// readers: its `reviewer` fields, not the shipped build form's.
    #[test]
    fn a_configured_form_s_readers_choose_what_a_reviewer_is_sent() {
        let (mut store, _) = store();
        let spec: crate::values::pipeline_load::FormSpec = toml::from_str(
            "[changed]\nreaders = [\"author\"]\n[summary]\nreaders = [\"reviewer\"]\n",
        )
        .unwrap();
        store.forms.insert("short".to_string(), spec);
        let (ticket, key) = running_of(&store, JobKind::Build);
        let job = store.jobs(ticket).unwrap()[0].id;
        store.set_job_node(job, "form:short").unwrap();
        let handoff = store
            .end_job_with_form(
                ticket,
                Some(&key),
                &key,
                "done",
                r#"{"changed": "CHANGED-x", "summary": "SUMMARY-x"}"#,
            )
            .unwrap();
        let text = reviewer_claims(Some(&handoff), None, &|h| {
            store.configured_reviewer_fields(h)
        });
        assert!(text.contains("SUMMARY-x"), "{text}");
        assert!(!text.contains("CHANGED-x"), "{text}");
    }

    #[test]
    fn every_node_of_section_3_has_a_form_with_its_readers() {
        for node in [
            "build",
            "fix",
            "repair",
            "diagnose",
            "questions",
            "merge",
            "review",
            "verify",
        ] {
            let form = form(node).unwrap();
            assert!(
                form.fields.iter().all(|field| !field.readers.is_empty()),
                "{node}"
            );
        }
        for node in AUTHOR_NODES {
            let form = form(node).unwrap();
            for name in ["changed", "check", "left_out", "weakened"] {
                let field = form.fields.iter().find(|field| field.name == name).unwrap();
                assert!(field.readers.contains(&Reader::Pr), "{node}.{name}");
            }
        }
        assert!(form("check").is_none());
    }
    /// t-1263: `reviewer_forms` accepts `failed` and `titles` on a verify,
    /// so the verify form lists them too.
    #[test]
    fn a_verify_form_takes_failed_and_titles() {
        use crate::store::reviewer_forms::verify_verdict;
        use crate::values::ids::FindingId;
        use crate::values::runner::JobOutput;

        let form = json!({
            "findings": {"7": "open"},
            "causes": {"7": "environment"},
            "failed": {"7": {"command": "cargo test", "error": "no space left"}},
            "elsewhere": ["An old bug in b"],
            "titles": {"elsewhere:0": "An old bug in b stops"}
        });
        // The form is accepted whole, and the verdict keeps both fields.
        let checked = validate("verify", "findings", &form.to_string());
        assert!(checked.is_ok(), "{checked:?}");
        let verdict = verify_verdict(&checked.unwrap(), &[FindingId(7)]).unwrap();
        let JobOutput::Verify { failed, titles, .. } = verdict else {
            panic!("not a verify verdict");
        };
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(titles["elsewhere:0"], "An old bug in b stops");

        // Each field still has its object shape: text is refused.
        for (field, text) in [("failed", "cargo test"), ("titles", "a title")] {
            let mut bad = form.clone();
            bad[field] = json!(text);
            let refused = verify_verdict(&bad, &[FindingId(7)]);
            assert!(refused.is_err(), "{field} as text was taken");
        }
    }
}
