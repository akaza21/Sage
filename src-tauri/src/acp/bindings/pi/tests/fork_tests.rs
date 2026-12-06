use super::*;
use sage_acp_core::goal::NativeRpcReply;

#[test]
fn admitted_context_and_steering_fork_the_exact_native_entry() {
    use crate::acp::tests::store::rewind::history;
    use sage_acp_protocol::session_control::SessionControl;
    for prompt in [
        Prompt::new("prompt", "Repeat").unwrap(),
        history::quoted_prompt(),
        history::file_prompt(),
    ] {
        let mut sender = saved_chat();
        let sent = sender
            .runtime
            .command(AdapterCommand::Prompt {
                prompt: prompt.clone(),
                client_message_id: RequiredText::new("client", "sent-prompt").unwrap(),
                access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
            })
            .unwrap();
        let sent = deliver(&mut sender.runtime, sent);
        let text = sent["message"].as_str().expect("native Pi prompt text");
        let mut history = history::History::new();
        history.turn(prompt.clone(), None);
        history.turn(prompt, Some("Steer the second turn"));
        history.unwritten(Prompt::new("prompt", "Unwritten B").unwrap());
        let target = history.target(0).unwrap();
        assert_eq!(target.following_messages, 2);
        let mut chat = saved_chat();
        let menu = chat
            .runtime
            .session_control(&SessionControl::ForkAt { target })
            .unwrap();
        let menu = deliver(&mut chat.runtime, menu);
        assert_eq!(menu["type"], "get_fork_messages");
        let fork = answer(
            &mut chat,
            &menu,
            json!({"messages":[
                {"entryId":"native-first","text":text},
                {"entryId":"native-second","text":text},
                {"entryId":"native-steer","text":"Steer the second turn"}
            ]}),
        )
        .expect("the verified target must produce a native fork");
        assert_eq!(
            fork,
            json!({"id":fork["id"],"type":"fork","entryId":"native-first"})
        );
        let state = answer(&mut chat, &fork, json!({"cancelled":false})).unwrap();
        let back = read_copy(&mut chat, &state);
        answer(&mut chat, &back, json!({"cancelled":false}));
        assert!(matches!(
            chat.runtime.take_native_rpc_reply(),
            Some(NativeRpcReply::Forked(_))
        ));
        assert_eq!(history.fixture.page_turns().len(), 3);
        assert!(chat.file(HOME).is_file());
    }
}
