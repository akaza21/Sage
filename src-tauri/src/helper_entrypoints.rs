pub fn run_workspace_search_helper_if_requested() {
    sage_workspace::search::helper_protocol::run_stdio_helper_if_requested();
}

pub fn run_browser_mcp_helper_if_requested() {
    #[cfg(windows)]
    sage_browser::run_stdio_helper_if_requested();
}

pub fn run_agents_mcp_helper_if_requested() {
    sage_acp_service::run_agents_mcp_bridge_if_requested();
}

pub fn run_voice_worker_if_requested() {
    sage_voice::run_stdio_worker_if_requested();
}
