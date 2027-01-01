use sage_gpui_chat::agent::ranked_slash_entries;
use sage_gpui_core::runtime::SlashCommandEntry;

#[test]
fn a_command_is_found_by_its_name_its_title_and_its_description() {
    let commands = [
        ("a11y-debugging", "Accessibility audit."),
        ("compact", "Summarize history to free up context."),
        ("plan", "Toggle plan mode."),
        ("usage", "Refresh provider quota."),
    ]
    .map(|(name, description)| SlashCommandEntry {
        name: name.to_owned(),
        description: description.to_owned(),
        hint: None,
        source_label: None,
        is_sage_builtin: false,
        is_action: false,
        native_control: None,
    });
    for (query, expected) in [
        ("/a11y-debugging", "a11y-debugging"),
        ("Plan mode", "plan"),
        ("billing", "usage"),
        ("summarize history", "compact"),
    ] {
        let found = ranked_slash_entries(query, &commands);
        let first = found.first().map(|entry| entry.name.as_str());
        assert_eq!(first, Some(expected), "{query}");
    }
}
