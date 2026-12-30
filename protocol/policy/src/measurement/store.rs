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
    last: u64,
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
    failed: Vec<(String, String, String, Path)>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            version: VERSION,
            enabled: true,
            entries: vec![],
            failed: vec![],
        }
    }
}
impl Store {
    pub fn from_blob(blob: &str) -> Self {
        if blob.len() > 1024 * 1024 {
            return Self::default();
        }
        serde_json::from_str::<Self>(blob)
            .ok()
            .filter(|s| {
                s.version == VERSION
                    && s.entries.len() <= 16
                    && s.failed.len() <= 64
                    && s.entries.iter().all(|(_, e)| {
                        e.samples.len() <= 48 && e.pc.as_ref().is_none_or(|(_, v)| v.len() <= 64)
                    })
            })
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
            // Evict ordinary evidence before an explicit Undo or ongoing trial.
            let i = self
                .entries
                .iter()
                .position(|(_, e)| !e.undone && !e.active && e.trial.blocked_until == 0)
                .unwrap_or(0);
            self.entries.remove(i);
        }
        self.entries.push((k.clone(), e));
        &mut self.entries.last_mut().unwrap().1
    }

    fn failed(&self, k: &Key, p: Path) -> bool {
        self.failed.iter().any(|(d, os, app, path)| {
            d == &k.device && os == &k.system && app == &k.app && *path == p
        })
    }
    fn samples(&self, now: u64, k: &Key, wanted: Source) -> Vec<Sample> {
        let mut selected: Vec<&(u64, Sample, Source)> = vec![];
        for (key, e) in &self.entries {
            if !same_screen(key, k) {
                continue;
            }
            for item in &e.samples {
                let (at, s, source) = item;
                if *source != wanted
                    || !fresh(now, *at, 30 * 86400)
                    || self.failed(k, s.path)
                    || !s.valid()
                {
                    continue;
                }

                if let Some(old) = selected.iter_mut().find(|x| x.1.path == s.path) {
                    if *at >= old.0 {
                        *old = item;
                    }
                } else {
                    selected.push(item);
                }
            }
        }
        selected.into_iter().map(|x| x.1.clone()).collect()
    }
    pub fn next_probe(
        &self,
        now: u64,
        k: &Key,
        b: Stream,
        fixed: &[Row],
        caps: &Caps,
        spent_ms: u32,
    ) -> Option<Probe> {
        if !self.enabled
            || spent_ms >= 4000
            || self.get(k).is_some_and(|e| {
                e.samples.len() >= 48
                    && e.samples
                        .iter()
                        .all(|(at, _, _)| fresh(now, *at, 30 * 86400))
            })
            || self.failed.len() >= 64
            || self.failed(k, b.path)
            || self
                .get(k)
                .is_some_and(|e| e.undone || now < e.trial.blocked_until)
        {
            return None;
        }
        let samples = self.samples(now, k, Source::Probe);
        let path = caps
            .paths(b, fixed)
            .into_iter()
            .find(|p| !self.failed(k, *p) && !samples.iter().any(|s| s.path == *p))?;
        let max_ms = 4000 - spent_ms;
        (max_ms >= 60000u32.div_ceil(path.mode.fps)).then_some(Probe {
            path,
            frames: 60,
            max_ms,
        })
    }
    pub fn add_sample(&mut self, now: u64, k: &Key, s: Sample, source: Source) {
        // A legacy stream report must cover two minutes at the negotiated rate.
        // Sparse summaries use add_stream with the actual foreground duration.
        if source == Source::Stream {
            self.add_stream(
                now,
                k,
                s.clone(),
                s.frames.checked_div(s.path.mode.fps).unwrap_or_default(),
            );
        } else {
            self.save_sample(now, k, s, source);
        }
    }
    pub fn add_stream(&mut self, now: u64, k: &Key, s: Sample, seconds: u32) {
        if seconds < 120 {
            return;
        }
        self.save_sample(now, k, s, Source::Stream);
    }
    fn save_sample(&mut self, now: u64, k: &Key, s: Sample, source: Source) {
        if !self.enabled || !s.valid() || self.failed(k, s.path) {
            return;
        }
        if source == Source::Stream
            && let Some(a) = self.get(k).and_then(|e| e.applied.as_ref())
            && a.stream.path == s.path
            && a.baseline.path != s.path
            && matches!(a.reason, Reason::FrameBudget | Reason::FewerMisses)
        {
            let baseline = |source| {
                self.samples(now, k, source)
                    .into_iter()
                    .find(|x| x.path == a.baseline.path)
            };
            if let Some(old) = baseline(Source::Stream).or_else(|| baseline(Source::Probe)) {
                let no_gain = match a.reason {
                    Reason::FewerMisses => s.missed_per_mille >= old.missed_per_mille,
                    _ => {
                        s.time() * u64::from(s.path.mode.fps)
                            >= old.time() * u64::from(old.path.mode.fps)
                    }
                };
                if no_gain || s.missed_per_mille > old.missed_per_mille {
                    let e = self.entry(k);
                    e.trial.observe(now, Outcome::Regression);
                    e.active = false;
                    e.applied = None;
                }
            }
        }
        let e = self.entry(k);
        e.samples
            .retain(|(_, x, src)| x.path != s.path || *src != source);
        if e.samples.len() >= 48 {
            e.samples.remove(0);
        }
        e.samples.push((now, s, source));
    }
    pub fn add_failure(&mut self, _now: u64, k: &Key, path: Path) {
        if self.failed.len() < 64 && !self.failed(k, path) {
            self.failed
                .push((k.device.clone(), k.system.clone(), k.app.clone(), path));
        }
    }
    pub fn add_link(&mut self, now: u64, k: &Key, link: Link) {
        self.entry(k).link = Some((now, link));
    }
    pub fn add_pc(&mut self, now: u64, k: &Key, pc: Vec<Encoder>) {
        self.entry(k).pc = (pc.len() <= 64).then_some((now, pc));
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
        let streams = self.samples(now, k, Source::Stream);
        let probes = self.samples(now, k, Source::Probe);
        // Rescue takes the real observation wherever available, independently per path.
        let samples: Vec<_> = streams
            .iter()
            .chain(
                probes
                    .iter()
                    .filter(|p| !streams.iter().any(|s| s.path == p.path)),
            )
            .filter(|s| caps.legal(s.path))
            .cloned()
            .collect();
        let e = self.entry(k);
        e.active = false;
        let prior = e.applied.take();
        if e.undone || now < e.last || !caps.legal(b.path) {
            return None;
        }
        e.last = now;
        let candidates = paths::candidates(
            b,
            &samples,
            e.link
                .as_ref()
                .filter(|x| fresh(now, x.0, 600))
                .map(|x| &x.1),
        );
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
        let mut request = Request {
            now,
            key: k.clone(),
            baseline: b,
            fixed: fixed.to_vec(),
            candidates,
            record,
            enabled: true,
            blocked_until: e.trial.blocked_until,
        };
        // Keep a qualifying incumbent until the comparison is settled. A fresh
        // alternative cannot reset the loss count on every launch.
        let incumbent = prior
            .as_ref()
            .filter(|a| a.baseline == b && request.candidates.contains(&a.stream));
        let decision = incumbent.and_then(|a| {
            let all = std::mem::replace(&mut request.candidates, vec![a.stream]);
            let current = super::choose(&request, Some((&streams, &probes)));
            request.candidates = all;
            current
        });
        let d = decision.or_else(|| super::choose(&request, Some((&streams, &probes))))?;
        let a = Applied {
            baseline: b,
            stream: d.stream?,
            rows: d.rows,
            reason: d.reason?,
            before: d.before,
            after: d.after,
            limit: d.limit,
        };
        if prior
            .as_ref()
            .is_none_or(|old| old.stream != a.stream || old.baseline != b)
        {
            e.shown = 0;
            e.trial = Trial::default();
        }
        e.applied = Some(a.clone());
        e.active = true;
        Some(a)
    }
    pub fn ended_with_book(
        &mut self,
        now: u64,
        k: &Key,
        book: &rubylight_native_api::advice::Book,
    ) {
        let outcome = self
            .get(k)
            .and_then(|e| e.applied.as_ref())
            .map_or(Outcome::Tie, |a| a.from_history(book, now));
        self.ended(now, k, outcome);
    }
    pub fn ended(&mut self, now: u64, k: &Key, outcome: Outcome) {
        let e = self.entry(k);
        if e.active && now >= e.last {
            e.active = false;
            e.shown = e.shown.saturating_add(1);
            if e.trial.observe(now, outcome) == Action::Undo {
                e.applied = None;
            }
        }
    }
    pub fn line(&self, now: u64, k: &Key) -> Option<Line> {
        let e = self.get(k)?;
        if !self.enabled || !fresh(now, e.last, 30 * 86400) || e.shown >= 3 {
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
        for (key, e) in &mut self.entries {
            if same_screen(key, k) {
                e.samples.clear();
                e.applied = None;
            }
        }
    }
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            for (_, e) in &mut self.entries {
                e.active = false;
                e.applied = None;
            }
        }
    }
}
fn same_screen(a: &Key, b: &Key) -> bool {
    a.device == b.device && a.screen == b.screen && a.system == b.system && a.app == b.app
}
