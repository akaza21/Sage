use serde_json::{Value, json};

use super::super::tests::{initialized, prompt};
use super::*;

fn call(bridge: &mut SdkBridge, id: &str, name: &str, input: Value) -> Inbound {
    bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":format!("m-{id}"),"content":[
            {"type":"tool_use","id":id,"name":name,"input":input}]}}))
        .unwrap()
}

fn result(bridge: &mut SdkBridge, id: &str, text: &str, output: Value) -> Inbound {
    bridge
        .inbound(
            &json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
            {"type":"tool_result","tool_use_id":id,"content":text}]},"tool_use_result":output}),
        )
        .unwrap()
}

fn plans(inbound: &Inbound) -> Vec<Vec<(&str, &str)>> {
    inbound
        .events
        .iter()
        .filter_map(|event| match event {
            BridgeEvent::Plan(entries) => Some(
                entries
                    .iter()
                    .map(|entry| {
                        let status = match entry.state {
                            NormalizedPlanState::Pending => "pending",
                            NormalizedPlanState::InProgress => "in_progress",
                            NormalizedPlanState::Completed => "completed",
                            NormalizedPlanState::Failed | NormalizedPlanState::Skipped => "other",
                        };
                        (entry.label.as_str(), status)
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

fn create(bridge: &mut SdkBridge, call_id: &str, task: &str, subject: &str, active: &str) {
    let opened = call(
        bridge,
        call_id,
        "TaskCreate",
        json!({"subject":subject,"description":"","activeForm":active}),
    );
    assert!(opened.events.is_empty(), "a task call shows no tool row");
    result(
        bridge,
        call_id,
        &format!("Task #{task} created successfully: {subject}"),
        json!({"task":{"id":task,"subject":subject}}),
    );
}

#[test]
fn claude_codes_task_tools_keep_one_plan_across_creates_and_updates() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    call(
        &mut bridge,
        "c1",
        "TaskCreate",
        json!({"subject":"Write tests","description":"Cover the parser","activeForm":"Writing tests"}),
    );
    let first = result(
        &mut bridge,
        "c1",
        "Task #1 created successfully: Write tests",
        json!({"task":{"id":"1","subject":"Write tests"}}),
    );
    assert_eq!(plans(&first), [vec![("Write tests", "pending")]]);
    create(&mut bridge, "c2", "2", "Ship", "Shipping");

    call(
        &mut bridge,
        "u1",
        "TaskUpdate",
        json!({"taskId":"1","status":"in_progress"}),
    );
    let started = result(
        &mut bridge,
        "u1",
        "Updated task #1 status",
        json!({"success":true,"taskId":"1","updatedFields":["status"],
            "statusChange":{"from":"pending","to":"in_progress"}}),
    );
    assert_eq!(
        plans(&started),
        [vec![("Writing tests", "in_progress"), ("Ship", "pending")]]
    );

    call(
        &mut bridge,
        "u2",
        "TaskUpdate",
        json!({"taskId":"1","status":"completed"}),
    );
    result(
        &mut bridge,
        "u2",
        "Updated task #1 status",
        json!({"success":true,"taskId":"1","updatedFields":["status"]}),
    );
    call(
        &mut bridge,
        "u3",
        "TaskUpdate",
        json!({"taskId":"2","status":"deleted"}),
    );
    let deleted = result(
        &mut bridge,
        "u3",
        "Updated task #2 deleted",
        json!({"success":true,"taskId":"2","updatedFields":["deleted"]}),
    );
    assert_eq!(plans(&deleted), [vec![("Write tests", "completed")]]);
}

#[test]
fn a_refused_task_update_leaves_the_plan_and_a_listing_restores_it() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    create(&mut bridge, "c1", "1", "Write tests", "Writing tests");
    call(
        &mut bridge,
        "u1",
        "TaskUpdate",
        json!({"taskId":"9","status":"completed"}),
    );
    let refused = result(
        &mut bridge,
        "u1",
        "Task not found",
        json!({"success":false,"taskId":"9","updatedFields":[],"error":"Task not found"}),
    );
    assert!(refused.events.is_empty(), "{:?}", refused.events);

    // After a resume Sage has no list; Claude Code's own listing restores it.
    let mut resumed = initialized();
    prompt(&mut resumed, 3);
    call(&mut resumed, "l1", "TaskList", json!({}));
    let listed = result(
        &mut resumed,
        "l1",
        "#1 [in_progress] Write tests\n#2 [pending] Ship",
        json!({"tasks":[
            {"id":"1","subject":"Write tests","status":"in_progress","blockedBy":[]},
            {"id":"2","subject":"Ship","status":"pending","blockedBy":[]}]}),
    );
    assert_eq!(
        plans(&listed),
        [vec![("Write tests", "in_progress"), ("Ship", "pending")]]
    );
    call(&mut resumed, "g1", "TaskGet", json!({"taskId":"1"}));
    let read = result(
        &mut resumed,
        "g1",
        "Task #1",
        json!({"task":{"id":"1","subject":"Write tests","description":"","status":"in_progress","blocks":[],"blockedBy":[]}}),
    );
    assert!(read.events.is_empty(), "reading a task changes no plan");
}
