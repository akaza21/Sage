/// Unrestricted thread root listing (`list_threads(db, None)`).
pub(super) const LISTED_THREADS: &str =
    "WITH RECURSIVE open_chats(id,project_id,pinned) AS MATERIALIZED (
       SELECT t.chat_id,t.project_id,w.pinned FROM chat_tabs t
       JOIN projects p ON p.id=t.project_id AND p.kind IN ('user','privateChat')
       JOIN workbench_tabs w ON w.id=t.tab_id
       WHERE COALESCE(json_extract(w.metadata_json,'$.ephemeral'),0)=0
         AND NOT EXISTS(SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id=t.chat_id)
     ), family(chat_id,ancestor_id) AS (
       SELECT id,id FROM open_chats
     UNION
       SELECT f.chat_id,l.parent_chat_id FROM family f
       JOIN chat_lineage l ON l.child_chat_id=f.ancestor_id
         AND l.parent_project_id=l.child_project_id
     UNION
       SELECT f.chat_id,d.parent_chat_id FROM family f
       JOIN delegated_subthreads d ON d.child_chat_id=f.ancestor_id
     UNION
       SELECT f.chat_id,m.id FROM family f JOIN workbench_tabs w ON w.id=f.ancestor_id
       JOIN chats m ON m.id=json_extract(w.metadata_json,'$.parentChatId')
         AND m.project_id=w.project_id
     )
     SELECT c.project_id,IIF(p.kind='user',p.name,NULL),c.id,c.title,c.updated_at,o.pinned,
       (SELECT s.binding_id FROM agent_sessions s
        WHERE s.project_id=c.project_id AND s.chat_id=c.id
        ORDER BY s.ordinal DESC,s.id DESC LIMIT 1),c.created_at,NULL
     FROM open_chats o JOIN chats c ON c.id=o.id JOIN projects p ON p.id=c.project_id
     WHERE c.id NOT IN (SELECT f.chat_id FROM family f JOIN open_chats a ON a.id=f.ancestor_id
                        WHERE f.ancestor_id<>f.chat_id)
     ORDER BY c.updated_at DESC,c.id";

/// Selective PK-only thread root listing (`list_threads(db, Some(ids))`).
/// Evaluates `open_chats` as `NOT MATERIALIZED`, seeds recursive `family` only
/// from requested IDs, and still detects unrequested open ancestors via PK joins
/// (#1393).
pub(super) const LISTED_THREADS_BY_IDS: &str = "WITH RECURSIVE
       requested(id) AS (
         SELECT DISTINCT value FROM json_each(?1) WHERE typeof(value) = 'text'
       ),
       open_chats(id, project_id, pinned) AS NOT MATERIALIZED (
         SELECT t.chat_id, t.project_id, w.pinned
         FROM chat_tabs t
         JOIN projects p ON p.id = t.project_id AND p.kind IN ('user', 'privateChat')
         JOIN workbench_tabs w ON w.id = t.tab_id
         WHERE COALESCE(json_extract(w.metadata_json, '$.ephemeral'), 0) = 0
           AND NOT EXISTS (SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id = t.chat_id)
       ),
       seed(id, project_id, pinned) AS MATERIALIZED (
         SELECT o.id, o.project_id, o.pinned
         FROM requested r
         JOIN open_chats o ON o.id = r.id
       ),
       family(chat_id, ancestor_id) AS (
         SELECT id, id FROM seed
       UNION
         SELECT f.chat_id, l.parent_chat_id FROM family f
         JOIN chat_lineage l ON l.child_chat_id = f.ancestor_id
           AND l.parent_project_id = l.child_project_id
       UNION
         SELECT f.chat_id, d.parent_chat_id FROM family f
         JOIN delegated_subthreads d ON d.child_chat_id = f.ancestor_id
       UNION
         SELECT f.chat_id, m.id FROM family f
         JOIN workbench_tabs w ON w.id = f.ancestor_id
         JOIN chats m ON m.id = json_extract(w.metadata_json, '$.parentChatId')
           AND m.project_id = w.project_id
       )
     SELECT c.project_id, IIF(p.kind = 'user', p.name, NULL), c.id, c.title, c.updated_at, s.pinned,
       (SELECT ag.binding_id FROM agent_sessions ag
        WHERE ag.project_id = c.project_id AND ag.chat_id = c.id
        ORDER BY ag.ordinal DESC, ag.id DESC LIMIT 1),
       c.created_at, NULL
     FROM seed s
     JOIN chats c ON c.id = s.id
     JOIN projects p ON p.id = c.project_id
     WHERE NOT EXISTS (
       SELECT 1 FROM family f
       JOIN open_chats a ON a.id = f.ancestor_id
       WHERE f.chat_id = s.id AND f.ancestor_id <> f.chat_id
     )
     ORDER BY c.updated_at DESC, c.id";

/// Single-project thread family members lookup.
pub(super) const THREAD_CHATS: &str = "WITH RECURSIVE side_chats(chat_id,parent_chat_id) AS MATERIALIZED (
       SELECT id,json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
       WHERE project_id=?1 AND kind='chat' AND json_extract(metadata_json,'$.parentChatId') IS NOT NULL
     ), thread(thread_id,chat_id,parent_chat_id,subagent,attached) AS (
       SELECT id,id,NULL,0,1 FROM chats
       WHERE project_id=?1 AND id IN (SELECT value FROM json_each(?2))
     UNION
       SELECT t.thread_id,l.child_chat_id,l.parent_chat_id,t.subagent,
         EXISTS(SELECT 1 FROM chat_tabs c WHERE c.project_id=?1 AND c.chat_id=l.child_chat_id)
       FROM thread t
       CROSS JOIN chat_lineage l ON l.parent_project_id=?1 AND l.parent_chat_id=t.chat_id
     UNION
       SELECT t.thread_id,s.chat_id,t.chat_id,t.subagent,t.attached FROM thread t
       JOIN side_chats s ON s.parent_chat_id=t.chat_id
     UNION
       SELECT t.thread_id,d.child_chat_id,d.parent_chat_id,1,t.attached FROM thread t
       CROSS JOIN delegated_subthreads d ON d.project_id=?1 AND d.parent_chat_id=t.chat_id
     ), ranked AS (
       SELECT t.*,c.created_at,d.lifecycle,d.wait_reason,ROW_NUMBER() OVER (
         PARTITION BY t.thread_id
         ORDER BY t.chat_id=t.thread_id DESC,
           COALESCE(d.lifecycle IN ('queued','starting','running','waiting'),0) DESC,
           c.updated_at DESC,c.id
       ) AS place
       FROM thread t JOIN chats c ON c.id=t.chat_id
       LEFT JOIN delegated_subthreads d ON d.child_chat_id=t.chat_id WHERE t.attached
     )
     SELECT thread_id,chat_id,parent_chat_id,subagent,created_at,lifecycle,wait_reason
     FROM ranked WHERE place<=?3 ORDER BY thread_id,place";

/// Cross-project batched thread family members lookup for `#1396`.
pub(super) const THREAD_CHATS_BATCH: &str = "WITH RECURSIVE
       requested(project_id, thread_id) AS (
         SELECT DISTINCT json_extract(value, '$[0]'), json_extract(value, '$[1]')
         FROM json_each(?1)
       ),
       side_chats(project_id, chat_id, parent_chat_id) AS MATERIALIZED (
         SELECT w.project_id, w.id, json_extract(w.metadata_json, '$.parentChatId')
         FROM workbench_tabs w
         WHERE w.project_id IN (SELECT DISTINCT project_id FROM requested)
           AND w.kind = 'chat'
           AND json_extract(w.metadata_json, '$.parentChatId') IS NOT NULL
       ),
       thread(project_id, thread_id, chat_id, parent_chat_id, subagent, attached) AS (
         SELECT c.project_id, c.id, c.id, NULL, 0, 1
         FROM requested r
         JOIN projects p ON p.id = r.project_id AND p.kind IN ('user', 'privateChat')
         JOIN chats c ON c.project_id = r.project_id AND c.id = r.thread_id
       UNION
         SELECT t.project_id, t.thread_id, l.child_chat_id, l.parent_chat_id, t.subagent,
           EXISTS(SELECT 1 FROM chat_tabs ct WHERE ct.project_id = t.project_id AND ct.chat_id = l.child_chat_id)
         FROM thread t
         CROSS JOIN chat_lineage l
           ON l.parent_project_id = t.project_id AND l.parent_chat_id = t.chat_id
       UNION
         SELECT t.project_id, t.thread_id, s.chat_id, t.chat_id, t.subagent, t.attached
         FROM thread t
         JOIN side_chats s
           ON s.project_id = t.project_id AND s.parent_chat_id = t.chat_id
       UNION
         SELECT t.project_id, t.thread_id, d.child_chat_id, d.parent_chat_id, 1, t.attached
         FROM thread t
         CROSS JOIN delegated_subthreads d
           ON d.project_id = t.project_id AND d.parent_chat_id = t.chat_id
       ),
       ranked AS (
         SELECT t.*, c.created_at, d.lifecycle, d.wait_reason, ROW_NUMBER() OVER (
           PARTITION BY t.project_id, t.thread_id
           ORDER BY t.chat_id = t.thread_id DESC,
             COALESCE(d.lifecycle IN ('queued', 'starting', 'running', 'waiting'), 0) DESC,
             c.updated_at DESC, c.id
         ) AS place
         FROM thread t
         JOIN chats c ON c.id = t.chat_id
         LEFT JOIN delegated_subthreads d ON d.child_chat_id = t.chat_id
         WHERE t.attached
       )
     SELECT project_id, thread_id, chat_id, parent_chat_id, subagent, created_at, lifecycle, wait_reason
     FROM ranked
     WHERE place <= ?2
     ORDER BY project_id, thread_id, place";
