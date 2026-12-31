//! Deterministic content fingerprinting for widget specs, charts, and tables (`#1392`).

use std::io::{self, Write};

use super::types::{ChartPoint, ChartSeries, WidgetNode, WidgetSpec, WidgetTone};

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy)]
struct StableHasher(u64);

impl StableHasher {
    const fn new() -> Self {
        Self(FNV_OFFSET)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }

    fn write_f64(&mut self, v: f64) {
        let bits = if v == 0.0 {
            0.0_f64.to_bits()
        } else if v.is_nan() {
            f64::NAN.to_bits()
        } else {
            v.to_bits()
        };
        self.write_u64(bits);
    }

    fn write_str(&mut self, s: &str) {
        self.write_usize(s.len());
        self.write_bytes(s.as_bytes());
    }

    fn write_opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.write_u8(1);
                self.write_str(v);
            }
            None => self.write_u8(0),
        }
    }

    fn write_opt_f64(&mut self, v: Option<f64>) {
        match v {
            Some(val) => {
                self.write_u8(1);
                self.write_f64(val);
            }
            None => self.write_u8(0),
        }
    }

    fn write_opt_bool(&mut self, v: Option<bool>) {
        self.write_u8(match v {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        });
    }

    fn write_opt_tone(&mut self, tone: Option<WidgetTone>) {
        self.write_u8(match tone {
            None => 0,
            Some(WidgetTone::Neutral) => 1,
            Some(WidgetTone::Positive) => 2,
            Some(WidgetTone::Negative) => 3,
            Some(WidgetTone::Warning) => 4,
            Some(WidgetTone::Accent) => 5,
        });
    }

    fn hash_point(&mut self, pt: &ChartPoint) {
        self.write_str(&pt.label);
        self.write_f64(pt.value);
        self.write_opt_f64(pt.open);
        self.write_opt_f64(pt.high);
        self.write_opt_f64(pt.low);
        self.write_opt_f64(pt.close);
        self.write_opt_str(pt.target.as_deref());
        self.write_opt_str(pt.group.as_deref());
        self.write_opt_bool(pt.optional);
        self.write_opt_tone(pt.tone);
    }

    fn hash_series(&mut self, series: &ChartSeries) {
        self.write_str(&series.name);
        self.write_opt_tone(series.tone);
        self.write_opt_str(series.group.as_deref());
        self.write_opt_bool(series.optional);
        self.write_usize(series.data.len());
        for pt in &series.data {
            self.hash_point(pt);
        }
    }

    fn hash_table(&mut self, columns: &[String], rows: &[Vec<String>]) {
        self.write_usize(columns.len());
        for col in columns {
            self.write_str(col);
        }
        self.write_usize(rows.len());
        for row in rows {
            self.write_usize(row.len());
            for cell in row {
                self.write_str(cell);
            }
        }
    }

    const fn finish(self) -> u64 {
        self.0
    }
}

impl Write for StableHasher {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_bytes(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ChartPoint {
    pub fn content_fingerprint(&self) -> u64 {
        let mut h = StableHasher::new();
        h.hash_point(self);
        h.finish()
    }
}

impl ChartSeries {
    pub fn content_fingerprint(&self) -> u64 {
        let mut h = StableHasher::new();
        h.hash_series(self);
        h.finish()
    }
}

impl WidgetNode {
    pub fn content_fingerprint(&self) -> u64 {
        let mut h = StableHasher::new();
        let _ = serde_json::to_writer(&mut h, self);
        h.finish()
    }
}

impl WidgetSpec {
    pub fn content_fingerprint(&self) -> u64 {
        let mut h = StableHasher::new();
        let _ = serde_json::to_writer(&mut h, self);
        h.finish()
    }
}

pub fn chart_series_fingerprint(series: &[ChartSeries]) -> u64 {
    let mut h = StableHasher::new();
    h.write_usize(series.len());
    for s in series {
        h.hash_series(s);
    }
    h.finish()
}

pub fn table_content_fingerprint(columns: &[String], rows: &[Vec<String>]) -> u64 {
    let mut h = StableHasher::new();
    h.hash_table(columns, rows);
    h.finish()
}
