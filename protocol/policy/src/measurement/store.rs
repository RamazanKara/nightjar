//! Bounded local evidence for launch, shared by both clients.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodecCap {
    pub codec: Codec,
    pub max_width: u32,
    pub max_height: u32,
    pub max_fps: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Caps {
    pub codecs: Vec<CodecCap>,
    pub outputs: Vec<Output>,
    pub pacings: Vec<Pacing>,
    pub refresh_millihz: u32,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Probe {
    pub path: Path,
    pub frames: u32,
    pub max_ms: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Stream,
    Probe,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Applied {
    pub baseline: Stream,
    pub stream: Stream,
    pub rows: Vec<Row>,
    pub reason: Reason,
    pub before: u64,
    pub after: u64,
    pub limit: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Line {
    #[serde(flatten)]
    pub applied: Applied,
    pub can_undo: bool,
}
impl std::ops::Deref for Line {
    type Target = Applied;
    fn deref(&self) -> &Applied {
        &self.applied
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    samples: Vec<(u64, Sample, Source)>,
    failed: Vec<Path>,
    link: Option<(u64, Link)>,
    pc: Option<(u64, Vec<Encoder>)>,
    applied: Option<Applied>,
    trial: Trial,
    shown: u8,
    undone: bool,
    active: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Store {
    version: u32,
    enabled: bool,
    entries: Vec<(Key, Entry)>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            version: VERSION,
            enabled: true,
            entries: vec![],
        }
    }
}
impl Store {
    pub fn from_blob(blob: &str) -> Self {
        serde_json::from_str::<Self>(blob)
            .ok()
            .filter(|s| s.version == VERSION)
            .unwrap_or_default()
    }
    pub fn blob(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    fn get(&self, k: &Key) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, e)| e)
    }
    fn entry(&mut self, k: &Key) -> &mut Entry {
        let e = self
            .entries
            .iter()
            .position(|(key, _)| key == k)
            .map(|i| self.entries.remove(i).1)
            .unwrap_or_default();
        if self.entries.len() >= 16 {
            self.entries.remove(0);
        }
        self.entries.push((k.clone(), e));
        &mut self.entries.last_mut().unwrap().1
    }
    pub fn next_probe(
        &self,
        _now: u64,
        k: &Key,
        b: Stream,
        _fixed: &[Row],
        _caps: &Caps,
        spent_ms: u32,
    ) -> Option<Probe> {
        if !self.enabled
            || spent_ms >= 4000
            || self.get(k).is_some_and(|e| {
                e.undone
                    || e.failed.contains(&b.path)
                    || e.samples.iter().any(|(_, s, _)| s.path == b.path)
            })
        {
            return None;
        }
        Some(Probe {
            path: b.path,
            frames: 60,
            max_ms: 4000 - spent_ms,
        })
    }
    pub fn add_sample(&mut self, now: u64, k: &Key, s: Sample, source: Source) {
        let e = self.entry(k);
        e.samples.retain(|(_, x, _)| x.path != s.path);
        e.samples.push((now, s, source));
    }
    pub fn add_failure(&mut self, _now: u64, k: &Key, path: Path) {
        let e = self.entry(k);
        if !e.failed.contains(&path) {
            e.failed.push(path);
        }
    }
    pub fn add_link(&mut self, now: u64, k: &Key, link: Link) {
        self.entry(k).link = Some((now, link));
    }
    pub fn add_pc(&mut self, now: u64, k: &Key, pc: Vec<Encoder>) {
        self.entry(k).pc = Some((now, pc));
    }
    pub fn start(
        &mut self,
        now: u64,
        k: &Key,
        b: Stream,
        fixed: &[Row],
        caps: &Caps,
    ) -> Option<Applied> {
        if !self.enabled {
            return None;
        }
        let e = self.entry(k);
        e.active = false;
        if e.undone {
            return None;
        }
        let samples: Vec<_> = e
            .samples
            .iter()
            .filter(|(at, s, _)| {
                now.checked_sub(*at).is_some_and(|a| a <= 30 * 86400) && !e.failed.contains(&s.path)
            })
            .map(|(_, s, _)| s.clone())
            .collect();
        let candidates = samples
            .iter()
            .map(|s| Stream { path: s.path, ..b })
            .collect();
        let record = Record {
            version: VERSION,
            key: k.clone(),
            device_at: now,
            device: Device {
                refresh_millihz: caps.refresh_millihz,
                hot: false,
                low_battery: false,
                sound_path: None,
                sound_delay_us: None,
                samples,
            },
            link_at: e.link.as_ref().map_or(0, |x| x.0),
            link: e.link.clone().map(|x| x.1),
            pc_at: e.pc.as_ref().map_or(0, |x| x.0),
            pc: e.pc.clone().map(|x| x.1),
        };
        let d = decide(&Request {
            now,
            key: k.clone(),
            baseline: b,
            fixed: fixed.to_vec(),
            candidates,
            record,
            enabled: true,
            blocked_until: e.trial.blocked_until,
        });
        let a = Applied {
            baseline: b,
            stream: d.stream?,
            rows: d.rows,
            reason: d.reason?,
            before: d.before,
            after: d.after,
            limit: d.limit,
        };
        if e.applied.as_ref().is_none_or(|old| old.stream != a.stream) {
            e.shown = 0;
            e.trial = Trial::default();
        }
        e.applied = Some(a.clone());
        e.active = true;
        Some(a)
    }
    pub fn ended(&mut self, now: u64, k: &Key, outcome: Outcome) {
        let e = self.entry(k);
        if e.active {
            e.active = false;
            e.shown = e.shown.saturating_add(1);
            if e.trial.observe(now, outcome) == Action::Undo {
                e.applied = None;
            }
        }
    }
    pub fn line(&self, _now: u64, k: &Key) -> Option<Line> {
        let e = self.get(k)?;
        if !self.enabled || e.shown >= 3 {
            return None;
        }
        Some(Line {
            applied: e.applied.clone()?,
            can_undo: true,
        })
    }
    pub fn undo(&mut self, _now: u64, k: &Key) {
        let e = self.entry(k);
        e.undone = true;
        e.applied = None;
        e.active = false;
    }
    pub fn dismiss(&mut self, k: &Key) {
        self.entry(k).shown = 3;
    }
    pub fn measure_again(&mut self, k: &Key) {
        self.entries.retain(|(key, _)| key != k);
    }
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
}
