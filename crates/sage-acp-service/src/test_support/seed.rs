use std::path::Path;

use sage_acp_store::{insert_project_row, insert_root, seed_chat_in, seed_empty_project};
use sage_core::time::now_millis;
use sage_db::database::Database;
use uuid::Uuid;

pub struct SeededProject {
    pub id: String,
    pub root_id: String,
    pub chat_id: String,
}

pub fn create_project_with_chat(database: &Database, root: &Path) -> SeededProject {
    let root = sage_core::win32_path::simplified(&root.canonicalize().unwrap());
    let id = Uuid::new_v4().to_string();
    let root_id = Uuid::new_v4().to_string();
    let now = now_millis();
    let mut connection = database.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    insert_project_row(&transaction, &id, "Project", now).unwrap();
    insert_root(&transaction, &id, &root_id, &root, 0).unwrap();
    seed_empty_project(&transaction, &id, Some(&root_id), now).unwrap();
    let chat_id = seed_chat_in(&transaction, &id, None, now).unwrap();
    transaction.commit().unwrap();
    SeededProject {
        id,
        root_id,
        chat_id,
    }
}

pub fn create_chat(database: &Database, project_id: &str) -> String {
    let mut connection = database.write_connection().unwrap();
    let transaction = connection.transaction().unwrap();
    let chat_id = seed_chat_in(&transaction, project_id, None, now_millis()).unwrap();
    transaction.commit().unwrap();
    chat_id
}
