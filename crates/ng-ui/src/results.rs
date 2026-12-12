//! Analysis outputs read back from `sessions/<id>/pipeline/`. The review page draws only what is on
//! disk, so what you see is exactly what the pipeline saved for that session, whichever run made it.

use ng_core::Marker;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The jaw signal as saved by the signal stage (`signal.csv`).
#[derive(Default)]
pub struct SignalTrace {
    pub t: Vec<f64>,
    pub envelope: Vec<f64>,
    pub filtered: Vec<f64>,
    pub threshold: Vec<f64>,
    pub noise: Vec<f64>,
    /// Contiguous chewing runs as `(start_s, end_s)`.
    pub runs: Vec<(f64, f64)>,
}

impl SignalTrace {
    pub fn points(&self, ys: &[f64]) -> Vec<[f64; 2]> {
        self.t.iter().zip(ys).map(|(t, y)| [*t, *y]).collect()
    }

    pub fn max_envelope(&self) -> f64 {
        self.envelope.iter().copied().fold(0.0, f64::max)
    }
}

/// One camera bite candidate from `fusion.csv`.
pub struct FusionBite {
    pub t: f64,
    pub confirmed: bool,
}

/// Everything the review page shows for one session.
#[derive(Default)]
pub struct SessionResults {
    pub signal_summary: Option<Value>,
    pub signal: Option<SignalTrace>,
    pub vision_summary: Option<Value>,
    pub annotated: Vec<PathBuf>,
    pub fusion_summary: Option<Value>,
    pub fusion: Vec<FusionBite>,
    pub metrics: Option<Value>,
    pub plots: Vec<(&'static str, PathBuf)>,
    pub markers: Vec<Marker>,
    /// `device_ms` of the first sensor sample: time zero of every analysis timeline.
    pub t0_device_ms: Option<u64>,
    /// Problems reading files that exist (missing files are not errors).
    pub errors: Vec<String>,
}

const PLOTS: [(&str, &str); 4] = [
    ("Timeline", "behavior_timeline.png"),
    ("Chew rate", "behavior_chew_rate.png"),
    ("Bite intervals", "behavior_bite_intervals.png"),
    ("Cumulative chews", "behavior_cumulative.png"),
];

impl SessionResults {
    pub fn load(session: &Path) -> Self {
        let dir = session.join("pipeline");
        let mut out = Self { markers: ng_core::read_markers(session), ..Default::default() };
        out.signal_summary = out.json(&dir.join("signal_summary.json"));
        out.vision_summary = out.json(&dir.join("vision_summary.json"));
        out.fusion_summary = out.json(&dir.join("fusion_summary.json"));
        out.metrics = out.json(&dir.join("metrics.json"));
        out.signal = read_signal(&dir.join("signal.csv"));
        out.t0_device_ms = first_device_ms(&session.join("sensor.csv"));
        out.fusion = read_fusion(&dir.join("fusion.csv"));
        out.annotated = list_images(&dir.join("annotated"));
        out.plots = PLOTS
            .iter()
            .map(|(label, file)| (*label, dir.join(file)))
            .filter(|(_, path)| path.exists())
            .collect();
        out
    }

    /// A marker's position on the analysis timeline (seconds since the first sensor sample).
    pub fn marker_x(&self, marker: &Marker) -> f64 {
        match self.t0_device_ms {
            Some(t0) if marker.device_ms > 0 => (marker.device_ms as f64 - t0 as f64) / 1000.0,
            _ => f64::from(marker.t_s),
        }
    }

    /// Operator markers plus the detected meal start/end, as vertical plot rules.
    pub fn rules(&self, t: &crate::ui::theme::Tokens) -> Vec<crate::widgets::Rule> {
        let mut rules: Vec<crate::widgets::Rule> = self
            .markers
            .iter()
            .map(|marker| crate::widgets::Rule { x: self.marker_x(marker), label: marker.label.clone(), color: t.warning })
            .collect();
        for (key, label) in [("meal_start_s", "meal start (detected)"), ("meal_end_s", "meal end (detected)")] {
            if let Some(x) = self.metrics.as_ref().and_then(|m| m.get(key)).and_then(Value::as_f64) {
                rules.push(crate::widgets::Rule { x, label: label.to_string(), color: t.text_dim });
            }
        }
        rules
    }

    /// Whether any stage has saved output.
    pub fn analyzed(&self) -> bool {
        self.signal_summary.is_some()
            || self.vision_summary.is_some()
            || self.fusion_summary.is_some()
            || self.metrics.is_some()
    }

    fn json(&mut self, path: &Path) -> Option<Value> {
        let bytes = std::fs::read(path).ok()?;
        match serde_json::from_slice(&bytes) {
            Ok(value) => Some(value),
            Err(error) => {
                self.errors.push(format!("{}: {error}", path.display()));
                None
            }
        }
    }
}

/// Reads a CSV into its header and rows of fields. Fields here never contain commas.
fn read_csv(path: &Path) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let header: Vec<String> = lines.next()?.split(',').map(|s| s.trim().to_string()).collect();
    let rows = lines.map(|line| line.split(',').map(|s| s.trim().to_string()).collect()).collect();
    Some((header, rows))
}

fn column(header: &[String], name: &str) -> Option<usize> {
    header.iter().position(|h| h == name)
}

fn truthy(field: &str) -> bool {
    matches!(field, "1" | "True" | "true" | "1.0")
}

fn read_signal(path: &Path) -> Option<SignalTrace> {
    let (header, rows) = read_csv(path)?;
    let t_col = column(&header, "t")?;
    let num = |row: &[String], col: Option<usize>| -> f64 {
        col.and_then(|c| row.get(c)).and_then(|v| v.parse().ok()).unwrap_or(f64::NAN)
    };
    let (env, filt, thr, noise, chew) = (
        column(&header, "envelope"),
        column(&header, "filtered"),
        column(&header, "threshold"),
        column(&header, "noise"),
        column(&header, "chewing"),
    );
    let mut trace = SignalTrace::default();
    let mut run_start: Option<f64> = None;
    let mut last_t = 0.0;
    for row in &rows {
        let Some(t) = row.get(t_col).and_then(|v| v.parse::<f64>().ok()) else {
            continue;
        };
        trace.t.push(t);
        trace.envelope.push(num(row, env));
        trace.filtered.push(num(row, filt));
        trace.threshold.push(num(row, thr));
        trace.noise.push(num(row, noise));
        let chewing = chew.and_then(|c| row.get(c)).is_some_and(|v| truthy(v));
        match (chewing, run_start) {
            (true, None) => run_start = Some(t),
            (false, Some(start)) => {
                trace.runs.push((start, t));
                run_start = None;
            }
            _ => {}
        }
        last_t = t;
    }
    if let Some(start) = run_start {
        trace.runs.push((start, last_t));
    }
    (!trace.t.is_empty()).then_some(trace)
}

fn read_fusion(path: &Path) -> Vec<FusionBite> {
    let Some((header, rows)) = read_csv(path) else {
        return Vec::new();
    };
    let (Some(t_col), confirmed_col) = (column(&header, "t"), column(&header, "confirmed")) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let t = row.get(t_col)?.parse().ok()?;
            let confirmed = confirmed_col.and_then(|c| row.get(c)).is_some_and(|v| truthy(v));
            Some(FusionBite { t, confirmed })
        })
        .collect()
}

fn first_device_ms(path: &Path) -> Option<u64> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    let mut lines = std::io::BufReader::new(file).lines();
    let header = lines.next()?.ok()?;
    let col = header.split(',').position(|h| h.trim() == "device_ms")?;
    let row = lines.next()?.ok()?;
    row.split(',').nth(col)?.trim().parse().ok()
}

fn list_images(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jpg" || ext == "png"))
        .collect();
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_runs_are_contiguous_chewing_spans() {
        let dir = std::env::temp_dir().join(format!("ng-results-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = "t,envelope,filtered,threshold,noise,chewing\n\
                   0.0,1,0,2,1,0\n0.5,3,0,2,1,1\n1.0,3,0,2,1,1\n1.5,1,0,2,1,0\n2.0,3,0,2,1,True\n";
        std::fs::write(dir.join("signal.csv"), csv).unwrap();
        let trace = read_signal(&dir.join("signal.csv")).unwrap();
        assert_eq!(trace.t.len(), 5);
        assert_eq!(trace.runs, vec![(0.5, 1.5), (2.0, 2.0)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_fusion_file_is_no_bites() {
        let dir = std::env::temp_dir().join(format!("ng-fusion-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fusion.csv"), "\n").unwrap();
        assert!(read_fusion(&dir.join("fusion.csv")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
