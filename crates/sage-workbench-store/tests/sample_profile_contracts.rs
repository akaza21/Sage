#[path = "../examples/sample_profile/profile.rs"]
mod profile;
#[path = "../examples/sample_profile/turn.rs"]
mod turn;

use rusqlite::Connection;

#[test]
fn sample_profile_has_threads_open_requests_and_an_empty_project() {
    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-sample-profile");
    assert!(profile::create(temp.path()).is_err(), "folder exists");
    assert!(profile::ask(temp.path()).is_err(), "not a sample profile");
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);

    let folder = temp.path().join("sample");
    profile::create(&folder).unwrap();
    let count = |sql: &str| -> i64 {
        Connection::open(folder.join("profile").join("sage.db"))
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    };
    let open_requests = "SELECT COUNT(*) FROM server_requests WHERE state='received'";
    for (sql, expected) in [
        ("SELECT COUNT(*) FROM chats", 108),
        (
            "SELECT COUNT(*) FROM projects p WHERE kind='user'
             AND NOT EXISTS(SELECT 1 FROM chats c WHERE c.project_id=p.id)",
            2,
        ),
        ("SELECT COUNT(DISTINCT state) FROM turns", 3),
        ("SELECT COUNT(*) FROM chat_session_heads", 0),
        (open_requests, 0),
    ] {
        assert_eq!(count(sql), expected, "{sql}");
    }

    profile::ask(&folder).unwrap();
    assert_eq!(count(open_requests), 5);
    assert_eq!(count("SELECT COUNT(*) FROM turns WHERE state='running'"), 6);
}
