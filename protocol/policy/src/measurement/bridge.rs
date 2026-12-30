//! JSON operations for the Android blob owner.
use super::*;
use serde_json::json;

#[derive(Deserialize)]
struct Call {
    #[serde(default)]
    blob: String,
    #[serde(default)]
    now: u64,
    key: Option<Key>,
    book: Option<String>,
    #[serde(flatten)]
    op: Op,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Op {
    NextProbe {
        baseline: Stream,
        fixed: Vec<Row>,
        caps: Caps,
        spent_ms: u32,
    },
    AddSample {
        sample: Sample,
        source: Source,
        seconds: Option<u32>,
    },
    AddFailure {
        path: Path,
    },
    AddLink {
        link: Link,
    },
    AddPc {
        pc: Vec<Encoder>,
    },
    Start {
        baseline: Stream,
        fixed: Vec<Row>,
        caps: Caps,
    },
    Ended {
        outcome: Outcome,
    },
    Line,
    Undo,
    Dismiss,
    MeasureAgain,
    SetEnabled {
        enabled: bool,
    },
}
pub(super) fn call(input: &str) -> Option<String> {
    let Call {
        blob,
        now,
        key,
        op,
        book,
    } = serde_json::from_str(input).ok()?;
    let mut s = Store::from_blob(&blob);
    let mut result = serde_json::Value::Null;
    if let Op::SetEnabled { enabled } = op {
        s.set_enabled(enabled);
    } else {
        let k = &key?;
        match op {
            Op::NextProbe {
                baseline,
                fixed,
                caps,
                spent_ms,
            } => result = json!(s.next_probe(now, k, baseline, &fixed, &caps, spent_ms)),
            Op::AddSample {
                sample,
                source: Source::Stream,
                seconds: Some(seconds),
            } => s.add_stream(now, k, sample, seconds),
            Op::AddSample { sample, source, .. } => s.add_sample(now, k, sample, source),
            Op::AddFailure { path } => s.add_failure(now, k, path),
            Op::AddLink { link } => s.add_link(now, k, link),
            Op::AddPc { pc } => s.add_pc(now, k, pc),
            Op::Start {
                baseline,
                fixed,
                caps,
            } => {
                let mut pins = fixed;
                if let Some(text) = book {
                    let tips = rubylight_native_api::advice::Book::read(&text, |t| {
                        serde_json::from_str(t).ok()
                    });
                    pins.extend(crate::advice::trial_row(&tips));
                }
                result = json!(s.start(now, k, baseline, &pins, &caps));
            }
            Op::Ended { outcome } => {
                if let Some(text) = book.filter(|_| outcome == Outcome::Tie) {
                    let tips = rubylight_native_api::advice::Book::read(&text, |t| {
                        serde_json::from_str(t).ok()
                    });
                    s.ended_with_book(now, k, &tips);
                } else {
                    s.ended(now, k, outcome);
                }
            }
            Op::Line => result = json!(s.line(now, k)),
            Op::Undo => s.undo(now, k),
            Op::Dismiss => s.dismiss(k),
            Op::MeasureAgain => s.measure_again(k),
            Op::SetEnabled { .. } => unreachable!(),
        }
    }
    Some(json!({"blob":s.blob(),"result":result,"enabled":s.enabled()}).to_string())
}
