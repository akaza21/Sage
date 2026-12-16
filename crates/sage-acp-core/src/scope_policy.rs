use serde_json::Value;

pub trait ScopePolicy {
    fn thread_of<'a>(&self, frame: &'a Value) -> Option<&'a str>;
    fn opens_thread(&self, method: &str) -> bool;
    fn thread_in_result<'a>(&self, result: &'a Value) -> Option<&'a str>;
    fn child_announced<'a>(&self, frame: &'a Value) -> Option<&'a str>;
    fn request_resolved<'a>(&self, frame: &'a Value) -> Option<&'a Value>;
    fn thread_released<'a>(&self, frame: &'a Value) -> Option<&'a str>;
    fn thread_closed<'a>(&self, frame: &'a Value) -> Option<&'a str>;
    fn is_handshake_request(&self, method: &str) -> bool;
    fn is_handshake_notification(&self, method: &str) -> bool;
    fn is_fork_request(&self, _method: &str) -> bool {
        false
    }
}
