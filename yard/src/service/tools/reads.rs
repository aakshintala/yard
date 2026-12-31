//! `yard job show`: preserve the job record while separating placement from
//! actual execution, including plain helpers with no ticket or lane.
use super::{Store, output};
use crate::cli::{CliError, Output};
use crate::types::JobId;

pub(crate) fn show(store: &Store, id: JobId) -> Result<Output, CliError> {
    let machines = store
        .machine_job(id.0)?
        .ok_or_else(|| CliError::Service(format!("no job {}", id.0)))?;
    let machine_line = format!(
        "selected {}; actual {}; {}",
        machines["selected_host"].as_str().unwrap_or("unknown"),
        machines["actual_host"].as_str().unwrap_or("unknown"),
        machines["status"].as_str().unwrap_or("unknown")
    );
    if machines["kind"] == "helper" {
        let helper = store.helper(id)?;
        return Ok(output(
            serde_json::json!({
                "job": id.0, "host": machines["selected_host"], "kind": "helper",
                "state": helper.state, "role": helper.role, "machines": machines,
            }),
            format!("job {} (Helper): {machine_line}", id.0),
        ));
    }
    let (job, ticket, host) = store
        .job_placed(id)?
        .ok_or_else(|| CliError::Service(format!("no job {}", id.0)))?;
    let tools = store.job_tools(job.id)?;
    let mut text = format!(
        "job {} ({:?}) of {ticket}: {machine_line}\ntools: {}",
        job.id.0,
        job.kind,
        tools
            .as_ref()
            .map_or("unpinned", |(version, _)| version.as_str())
    );
    if let Some((_, unpinned)) = &tools
        && !unpinned.is_empty()
    {
        text.push_str(&format!("\nskills not pinned for: {}", unpinned.join(", ")));
    }
    if let Some(moving) = store.job_move(job.id)? {
        text.push_str(&format!(
            "\na retool to {} by {} is not recorded yet; yardd records it when the host answers",
            moving.to.as_deref().unwrap_or("current"),
            moving.by
        ));
    }
    Ok(output(
        serde_json::json!({
            "job": job.id.0, "ticket": ticket.0, "host": host, "kind": job.kind,
            "state": job.state, "tools": tools.as_ref().map(|(version, _)| version),
            "unpinned_skills": tools.map(|(_, unpinned)| unpinned).unwrap_or_default(), "machines": machines,
        }),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_show_never_calls_a_placement_a_running_process() {
        let (store, _) = crate::store::testing::as_running_activation(
            crate::store::testing::store().0,
            "coordinator",
        );
        let helper = store.new_helper("model-a").unwrap();
        store
            .place_helper(helper.id, "example/widgets", "helper-host")
            .unwrap();
        let output = show(&store, helper.id).unwrap();
        assert_eq!(output.value["machines"]["selected_host"], "helper-host");
        assert!(output.value["machines"]["actual_host"].is_null());
        assert!(
            output
                .text
                .contains("selected helper-host; actual unknown; starting")
        );
    }
}
