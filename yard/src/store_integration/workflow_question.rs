//! Workflow comparison and owner approval cards. Edit for this integration.
use crate::store::testing::permissions_question;
use crate::types::TicketId;
const PATH: &str = ".github/workflows/app.yml";
#[test]
fn owner_card_names_each_risk_from_the_workflow_comparison() {
    use crate::conductor::workflow_edits;
    use crate::ports::git::WorkflowFile;
    let base = "on: push\npermissions: {contents: read}\njobs: {build: {steps: [{run: echo ok}]}}";
    let cases = [
        (
            base.replace("echo ok", "\"echo ${{ secrets.DEPLOY_KEY }}\""),
            "a job could use a secret",
            "secret DEPLOY_KEY",
        ),
        (
            base.replace("steps:", "secrets: inherit, steps:"),
            "a job could use a secret",
            "secrets: inherit",
        ),
        (
            base.replace("steps:", "environment: production, steps:"),
            "a job could use an environment",
            "environment production.",
        ),
        (
            base.replace("on: push", "on: pull_request_target"),
            "a workflow could run on pull_request_target",
            "pull_request_target",
        ),
        (
            base.replace("echo ok", "\"echo ${{ secrets[expr] }}\""),
            "Yard can't tell what a workflow could do",
            "cannot tell",
        ),
        (
            base.replace("on: push", "on: workflow_run"),
            "a workflow could run on workflow_run",
            "workflow_run",
        ),
        (
            base.replace(
                "build: {",
                "candidate-publish: {permissions: {contents: write}}, build: {",
            ),
            "a job could write to the repo",
            "candidate-publish gains contents: write",
        ),
        (
            base.replace("permissions: {contents: read}\n", ""),
            "a job could get the repository's default access",
            "repository's default permissions",
        ),
        (
            "jobs: [".to_string(),
            "Yard can't tell what a workflow could do",
            "cannot tell",
        ),
        (
            base.replace("contents: read", "id-token: write"),
            "a job could sign in to outside services",
            "id-token",
        ),
        (
            base.replace("contents: read", "issues: write"),
            "a job could write to issues",
            "issues: write",
        ),
    ];
    for (head, title, detail) in cases {
        let files = [WorkflowFile {
            path: PATH.into(),
            head: Some(head),
            remote: Some(base.into()),
            base: Some(base.into()),
        }];
        let edits = workflow_edits(&files);
        assert_eq!(edits.permissions, [PATH]);
        let card = permissions_question("Build", TicketId(293), "yard", &edits.changes, 200);
        assert_eq!(card.title, format!("t-293: {title}"));
        assert!(card.recommendation.starts_with("Yard recommends nothing"));
        assert_eq!(
            card.options[1].for_.as_deref(),
            Some(["The workflow change is not pushed.".to_string()].as_slice())
        );
        assert!(
            !card
                .context
                .iter()
                .any(|line| line == "No permission changes.")
        );
        assert!(
            card.context
                .iter()
                .any(|line| line.contains(PATH) && line.contains(detail)),
            "{detail}: {:?}",
            card.context
        );
        assert!(
            card.options[0]
                .against
                .as_ref()
                .unwrap()
                .iter()
                .any(|line| line.contains(PATH) && line.contains(detail))
        );
        assert!(
            !card
                .context
                .iter()
                .any(|line| line.contains("Nothing is widened."))
        );
    }
    let head = base
        .replace("contents: read", "contents: write")
        .replace("echo ok", "\"echo ${{ secrets.KEY }}\"");
    let edits = workflow_edits(&[WorkflowFile {
        path: PATH.into(),
        head: Some(head),
        remote: Some(base.into()),
        base: Some(base.into()),
    }]);
    let card = permissions_question("Build", TicketId(293), "yard", &edits.changes, 200);
    assert_eq!(card.title, "t-293: a job could write to the repo");
    assert_eq!(card.options[0].against.as_ref().unwrap().len(), 2);
    assert!(card.context.iter().any(|line| line.contains("secret KEY")));
    assert!(
        card.context
            .iter()
            .any(|line| line.contains("contents: write"))
    );
}
