//! Local calendar-day & `HH:MM` formatting and same-day URL visit grouping (`LL9`).

use std::collections::HashMap;

use sage_workbench_store::Visit;

pub(super) struct HistoryGroup {
    pub day: (i32, u32, u32),
    pub ids: Vec<i64>,
    pub url: String,
    pub title: String,
    pub time_label: String,
}

pub(super) fn local_ymd_hm(ts_ms: i64) -> (i32, u32, u32, u32, u32) {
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
            return (
                tm.year + 1900,
                (tm.mon + 1).max(1) as u32,
                tm.mday.max(1) as u32,
                tm.hour.max(0) as u32,
                tm.min.max(0) as u32,
            );
        }
    }
    #[cfg(unix)]
    {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let t = secs as libc::time_t;
        // SAFETY: zeroed `libc::tm` and valid `time_t` pointer passed to POSIX `localtime_r`.
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return (
                tm.tm_year + 1900,
                (tm.tm_mon + 1).max(1) as u32,
                tm.tm_mday.max(1) as u32,
                tm.tm_hour.max(0) as u32,
                tm.tm_min.max(0) as u32,
            );
        }
    }
    let days = secs.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = (days - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = (y + i64::from(m <= 2)) as i32;
    let sod = secs.rem_euclid(86_400) as u32;
    (y, m, d, sod / 3600, (sod % 3600) / 60)
}

pub(super) fn group_same_day_visits(rows: &[Visit]) -> Vec<HistoryGroup> {
    let mut groups: Vec<HistoryGroup> = Vec::new();
    let mut index: HashMap<((i32, u32, u32), String), usize> = HashMap::new();
    for visit in rows {
        let (y, m, d, hh, mm) = local_ymd_hm(visit.visited_at);
        let day = (y, m, d);
        let title_opt = visit
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        if let Some(&idx) = index.get(&(day, visit.url.clone())) {
            let g = &mut groups[idx];
            g.ids.push(visit.id);
            if g.title == g.url
                && let Some(t) = title_opt
            {
                g.title = t.to_owned();
            }
        } else {
            let idx = groups.len();
            index.insert((day, visit.url.clone()), idx);
            groups.push(HistoryGroup {
                day,
                ids: vec![visit.id],
                url: visit.url.clone(),
                title: title_opt.unwrap_or(&visit.url).to_owned(),
                time_label: format!("{hh:02}:{mm:02}"),
            });
        }
    }
    groups
}

pub(super) fn day_section_label(
    day: (i32, u32, u32),
    today: (i32, u32, u32),
    yest: (i32, u32, u32),
) -> String {
    if day == today {
        "Today".to_owned()
    } else if day == yest {
        "Yesterday".to_owned()
    } else {
        format!("{:04}-{:02}-{:02}", day.0, day.1, day.2)
    }
}
