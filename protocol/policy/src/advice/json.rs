//! The tips as the Android app calls them: it keeps the book as a text it never looks into, and
//! gets back what to save and what to show. A call it cannot read changes nothing.
//!
//! - `{"do":"add","record":{...}}`: a stream ended.
//! - `{"do":"show","here":{...}}`: the player looks at Home. `tip` is what to say, or null.
//! - `{"do":"automatic","id":"..."}`: take the tip on Home, saving an automatic trial.
//! - `{"do":"answer","id":"...","answer":"accept|dismiss"}`: `done` is false when the tip is
//!   no longer the one on show; then nothing may be changed.
//! - `{"do":"undo"}`: `change` is the way back, or null.
//! - `{"do":"start", ...}`: choose a fresh automatic start on this PC and network.
//!
//! Every call carries `book` (the saved text, or null) and `now` in Unix seconds, and every answer
//! carries the `book` to save.

use rubylight_native_api::advice::{
    Answer, Arg, Book, Finding, Here, Kind, Record, Side, Template,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Call {
    #[serde(default)]
    book: Option<String>,
    now: u64,
    #[serde(flatten)]
    what: What,
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum What {
    Add {
        record: Box<Record>,
    },
    Show {
        here: Here,
        #[serde(default)]
        auto: super::Auto,
        #[serde(default)]
        measured: Vec<crate::measurement::Row>,
    },
    Automatic {
        id: String,
    },
    Answer {
        id: String,
        answer: Answer,
    },
    Undo,
    Start {
        usual: u32,
        peer: String,
        network: String,
        test: Option<super::TestSpeed>,
    },
}

/// One side in the details, with the value it stands for.
#[derive(Serialize)]
struct Line {
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Arg>,
    #[serde(flatten)]
    side: Side,
}

/// A finding ready to be put into words.
#[derive(Serialize)]
struct Tip {
    id: String,
    kind: Kind,
    missed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    automatic: bool,
    /// The PC it is about, as the record's place named it.
    peer: String,
    template: Template,
    args: Vec<Arg>,
    /// Absent for a hint without a setting ([`Kind::Router`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<Arg>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<Arg>,
    /// The streams in use first, then those with the suggested value.
    sides: Vec<Line>,
    /// The settings to write.
    change: rubylight_native_api::advice::Change,
}

impl Tip {
    fn new(finding: Finding, auto: super::Auto) -> Self {
        let sentence = finding.sentence();
        let (from, to) = finding.change.values().unzip();
        let mut sides = vec![Line {
            value: from,
            side: finding.now,
        }];
        sides.extend(finding.other.map(|side| Line { value: to, side }));
        Self {
            automatic: auto.accepts(&finding),
            id: finding.id,
            kind: finding.kind,
            missed: finding.missed,
            peer: finding.place.peer,
            template: sentence.template,
            args: sentence.args,
            from,
            to,
            sides,
            change: finding.change,
        }
    }
}

/// See the [module](self).
pub fn call(request: &str) -> String {
    let call: Call = match serde_json::from_str(request) {
        Ok(call) => call,
        Err(error) => {
            return serde_json::json!({"error": "invalid", "detail": error.to_string()})
                .to_string();
        }
    };
    let mut book = Book::read(call.book.as_deref().unwrap_or_default(), |text| {
        serde_json::from_str(text).ok()
    });
    let now = call.now;
    let mut answer = match call.what {
        What::Add { record } => {
            book.add(*record, now);
            serde_json::json!({})
        }
        What::Show {
            here,
            auto,
            measured,
        } => {
            let auto = auto.without_measured(&measured);
            serde_json::json!({"tip": book.show(&here, now).map(|finding| Tip::new(finding, auto))})
        }
        What::Automatic { id } => serde_json::json!({"done": book.accept_automatic(&id, now)}),
        What::Answer { id, answer } => {
            serde_json::json!({"done": book.answer(&id, answer, now)})
        }
        What::Undo => serde_json::json!({"change": book.undo(now)}),
        What::Start {
            usual,
            peer,
            network,
            test,
        } => {
            let kbps =
                super::measured_start(usual, &peer, &network, now, test.as_ref(), book.records());
            serde_json::json!({"kbps": kbps})
        }
    };
    // A number no JSON can hold never gets in: the meter and the reader both drop it.
    answer["book"] = serde_json::to_string(&book).unwrap_or_default().into();
    answer.to_string()
}
