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
    let Call { blob, now, key, op } = serde_json::from_str(input).ok()?;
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
            Op::AddSample { sample, source } => s.add_sample(now, k, sample, source),
            Op::AddFailure { path } => s.add_failure(now, k, path),
            Op::AddLink { link } => s.add_link(now, k, link),
            Op::AddPc { pc } => s.add_pc(now, k, pc),
            Op::Start {
                baseline,
                fixed,
                caps,
            } => result = json!(s.start(now, k, baseline, &fixed, &caps)),
            Op::Ended { outcome } => s.ended(now, k, outcome),
            Op::Line => result = json!(s.line(now, k)),
            Op::Undo => s.undo(now, k),
            Op::Dismiss => s.dismiss(k),
            Op::MeasureAgain => s.measure_again(k),
            Op::SetEnabled { .. } => unreachable!(),
        }
    }
    Some(json!({"blob":s.blob(),"result":result,"enabled":s.enabled()}).to_string())
}
