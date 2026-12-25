//! Local calendar-day & `HH:MM` formatting and same-day URL visit grouping (`LL9`, `MM6`, `P3-15`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use sage_workbench_store::Visit;

use crate::browser::format_suggestion_url;

pub(super) struct HistoryGroup {
    pub day: Day,
    pub ids: Vec<i64>,
    pub url: String,
    pub title: String,
    pub has_explicit_title: bool,
    pub time_label: String,
}

pub(super) type Day = (i32, u32, u32);

pub(super) fn local_ymd_hm(ts_ms: i64) -> (Day, String) {
    let at = |year: i32, month: i32, day: i32, hour: i32, minute: i32| {
        let time = format!("{:02}:{:02}", hour.max(0), minute.max(0));
        let day = (year + 1900, (month + 1).max(1) as u32, day.max(1) as u32);
        (day, time)
    };
    let secs = ts_ms.div_euclid(1000);
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Ctm {
            sec: i32,
            min: i32,
            hour: i32,
            mday: i32,
            mon: i32,
            year: i32,
            wday: i32,
            yday: i32,
            isdst: i32,
        }
        unsafe extern "C" {
            fn _localtime64_s(tm: *mut Ctm, time: *const i64) -> i32;
        }
        let mut tm = Ctm::default();
        // SAFETY: `tm` is zero-initialized and `secs` is a valid stack i64 pointer for UCRT `_localtime64_s`.
        if unsafe { _localtime64_s(&mut tm, &secs) } == 0 {
            return at(tm.year, tm.mon, tm.mday, tm.hour, tm.min);
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: `libc::tm` is a plain C struct; zero-initialization produces valid storage for `localtime_r`.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let t = secs as libc::time_t;
        // SAFETY: zeroed `libc::tm` and valid `time_t` pointer passed to POSIX `localtime_r`.
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return at(tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_hour, tm.tm_min);
        }
    }
    at(70, 0, 1, 0, 0)
}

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
