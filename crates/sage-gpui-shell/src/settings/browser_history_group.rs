//! Local calendar-day & `HH:MM` formatting and same-day URL visit grouping (`LL9`, `MM6`, `P3-15`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use sage_workbench_store::Visit;

use sage_gpui_core::browser::format_suggestion_url;

pub(super) struct HistoryGroup {
    pub day: Day,
    pub ids: Vec<i64>,
    pub url: String,
    pub title: String,
    pub has_explicit_title: bool,
    pub time_label: String,
}

pub(super) type Day = sage_gpui_core::platform::LocalDay;

pub(super) use sage_gpui_core::platform::local_ymd_hm;

pub(super) fn group_same_day_visits(rows: &[Visit]) -> Vec<HistoryGroup> {
    let mut groups: Vec<HistoryGroup> = Vec::new();
    let mut index: HashMap<(Day, &str), usize> = HashMap::new();
    for visit in rows {
        let (day, time_label) = local_ymd_hm(visit.visited_at);
        let title = visit.title.as_deref().map(str::trim);
        let title = title.filter(|title| !title.is_empty()).map(str::to_owned);
        let has_explicit_title = title.is_some();
        match index.entry((day, &visit.url)) {
            Entry::Occupied(known) => {
                let group = &mut groups[*known.get()];
                group.ids.push(visit.id);
                if let Some(title) = title.filter(|_| !group.has_explicit_title) {
                    group.title = title;
                    group.has_explicit_title = true;
                }
            }
            Entry::Vacant(first) => {
                first.insert(groups.len());
                groups.push(HistoryGroup {
                    day,
                    ids: vec![visit.id],
                    url: visit.url.clone(),
                    title: title.unwrap_or_else(|| format_suggestion_url(&visit.url)),
                    has_explicit_title,
                    time_label,
                });
            }
        }
    }
    groups
}

pub(super) fn day_section_label(day: Day, today: Day, yesterday: Day) -> String {
    match day {
        _ if day == today => "Today".to_owned(),
        _ if day == yesterday => "Yesterday".to_owned(),
        (year, month, day) => format!("{year:04}-{month:02}-{day:02}"),
    }
}
