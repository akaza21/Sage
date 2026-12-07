use serde::Deserialize;
use tauri::State;

use crate::browser::BrowserState;
use sage_browser::browsing_history::BrowsingHistory;
use sage_workbench_store::browser_history::{
    Cursor, HistoryHighlights, MAX_HIGHLIGHTS, MAX_PAGE, MAX_REMOVE, MAX_SEARCH_CHARS, VisitPage,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HistoryQuery {
    #[serde(default)]
    search: String,
    before: Option<Cursor>,
    limit: u32,
}

fn admit_query(query: HistoryQuery) -> Result<HistoryQuery, String> {
    if query.search.chars().count() > MAX_SEARCH_CHARS {
        return Err("history search is too long".into());
    }
    if !(1..=MAX_PAGE).contains(&query.limit) {
        return Err("history page size is out of range".into());
    }
    Ok(HistoryQuery {
        search: query.search.trim().to_owned(),
        ..query
    })
}

fn admit_ids(ids: Vec<i64>) -> Result<Vec<i64>, String> {
    if ids.is_empty() || ids.len() > MAX_REMOVE {
        return Err("history removal names too many or no visits".into());
    }
    Ok(ids)
}

async fn off_ui<T: Send + 'static, E: std::fmt::Display + Send + 'static>(
    history: BrowsingHistory,
    work: impl FnOnce(&BrowsingHistory) -> Result<T, E> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || work(&history))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn browser_history_page(
    state: State<'_, BrowserState>,
    query: HistoryQuery,
) -> Result<VisitPage, String> {
    let query = admit_query(query)?;
    off_ui(state.browsing_history.clone(), move |history| {
        history.page(query.search, query.before, query.limit)
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HighlightsQuery {
    frequent_limit: u32,
    recent_limit: u32,
}

fn admit_highlights_query(query: HighlightsQuery) -> Result<HighlightsQuery, String> {
    if !(1..=MAX_HIGHLIGHTS).contains(&query.frequent_limit)
        || !(1..=MAX_HIGHLIGHTS).contains(&query.recent_limit)
    {
        return Err("history highlights limit is out of range".into());
    }
    Ok(query)
}

#[tauri::command]
pub(crate) async fn browser_history_highlights(
    state: State<'_, BrowserState>,
    query: HighlightsQuery,
) -> Result<HistoryHighlights, String> {
    let query = admit_highlights_query(query)?;
    off_ui(state.browsing_history.clone(), move |history| {
        history.highlights(query.frequent_limit, query.recent_limit)
    })
    .await
}

#[tauri::command]
pub(crate) async fn browser_history_remove(
    state: State<'_, BrowserState>,
    ids: Vec<i64>,
) -> Result<usize, String> {
    let ids = admit_ids(ids)?;
    off_ui(state.browsing_history.clone(), move |history| {
        history.remove(ids)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_are_bounded_and_closed() {
        let query = |value| serde_json::from_value::<HistoryQuery>(value);
        assert!(query(serde_json::json!({ "limit": 50, "url": "https://example.com/" })).is_err());
        assert!(query(serde_json::json!({ "search": "a" })).is_err());
        assert!(
            query(serde_json::json!({
                "limit": 1,
                "before": { "visitedAt": 1, "id": 1, "extra": 0 }
            }))
            .is_err()
        );
        for limit in [0, MAX_PAGE + 1] {
            assert!(admit_query(query(serde_json::json!({ "limit": limit })).unwrap()).is_err());
        }
        let long = "x".repeat(MAX_SEARCH_CHARS + 1);
        assert!(
            admit_query(query(serde_json::json!({ "search": long, "limit": 1 })).unwrap()).is_err()
        );
        let admitted = admit_query(
            query(serde_json::json!({
                "search": "  docs ",
                "before": { "visitedAt": 5, "id": 2 },
                "limit": MAX_PAGE
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(admitted.search, "docs");
        assert_eq!(
            admitted.before,
            Some(Cursor {
                visited_at: 5,
                id: 2
            })
        );
    }

    #[test]
    fn removals_name_between_one_and_the_maximum_visits() {
        assert!(admit_ids(Vec::new()).is_err());
        assert!(admit_ids((0..=MAX_REMOVE as i64).collect()).is_err());
        assert_eq!(admit_ids(vec![3, 4]).unwrap(), vec![3, 4]);
    }

    #[test]
    fn highlights_queries_are_bounded_and_closed() {
        let query = |value| serde_json::from_value::<HighlightsQuery>(value);
        assert!(
            query(serde_json::json!({ "frequentLimit": 6, "recentLimit": 6, "extra": 1 })).is_err()
        );
        for bad in [0, MAX_HIGHLIGHTS + 1] {
            assert!(
                admit_highlights_query(
                    query(serde_json::json!({ "frequentLimit": bad, "recentLimit": 4 })).unwrap()
                )
                .is_err()
            );
            assert!(
                admit_highlights_query(
                    query(serde_json::json!({ "frequentLimit": 4, "recentLimit": bad })).unwrap()
                )
                .is_err()
            );
        }
        let admitted = admit_highlights_query(
            query(serde_json::json!({ "frequentLimit": 6, "recentLimit": 8 })).unwrap(),
        )
        .unwrap();
        assert_eq!(admitted.frequent_limit, 6);
        assert_eq!(admitted.recent_limit, 8);
    }
}
