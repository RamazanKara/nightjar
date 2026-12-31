//! A larger receive buffer and protection from the TV's memory killer, for Nightjar Root.
//!
//! webOS lets a socket have at most 512 KiB (`net.core.rmem_max`), a tenth of what Nightjar asks for
//! at 4K and 120 fps, and only root may raise it (`SO_RCVBUFFORCE` needs `CAP_NET_ADMIN`). On some
//! webOS releases an app also starts without the protection webOS's own media services have from the
//! kernel ending them when memory runs low.
//!
//! Both only ever go one way: the limit up, the score down. The limit lasts until the TV restarts;
//! the protection is this process's own and ends with it.

use crate::homebrew::{Tv, run};
use crate::logf;

/// Room for `nightjar_core::video::recv_buffer_size` (about 5.5 MiB at 4K and 120 fps). It is a
/// limit: no socket takes more than it asks for.
const RECEIVE_LIMIT: u64 = 8 * 1024 * 1024;

/// What webOS gives its own media services. Not -1000, which would keep the kernel from ending
/// Nightjar even when Nightjar is what fills the memory.
const OOM_SCORE: i32 = -500;

/// Where the kernel keeps both; a test has a folder of its own.
pub struct Proc<'a>(pub &'a str);

pub const PROC: Proc<'static> = Proc("/proc");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    receive: Option<u64>,
    oom_score: Option<i32>,
}

impl Proc<'_> {
    fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(format!("{}/{file}", self.0)).ok()
    }

    fn limits(&self, process: u32) -> Limits {
        let number = |file: &str| Some(self.read(file)?.trim().to_owned());
        Limits {
            receive: number("sys/net/core/rmem_max").and_then(|n| n.parse().ok()),
            oom_score: number(&format!("{process}/oom_score_adj")).and_then(|n| n.parse().ok()),
        }
    }

    /// When the process started, in the kernel's ticks: the 20th word after its name, which is in
    /// brackets and may hold anything.
    fn started(&self, process: u32) -> Option<u64> {
        let stat = self.read(&format!("{process}/stat"))?;
        let (_, after) = stat.rsplit_once(") ")?;
        after.split(' ').nth(19)?.parse().ok()
    }

    /// The command that changes what is not yet as wanted, or `None`. It holds nothing but the
    /// numbers above and this process's own.
    ///
    /// Root may count processes from another start than an app in its jail does. The command
    /// therefore writes the score only where the process of that number also started at the same
    /// tick; anything else is not Nightjar.
    fn command(&self, process: u32, now: Limits) -> Option<String> {
        let proc = self.0;
        let mut steps = Vec::new();
        if now.receive.is_some_and(|limit| limit < RECEIVE_LIMIT) {
            let file = format!("{proc}/sys/net/core/rmem_max");
            steps.push(format!(
                "[ \"$(cat {file})\" -lt {RECEIVE_LIMIT} ] && echo {RECEIVE_LIMIT} > {file}"
            ));
        }
        if now.oom_score.is_some_and(|score| score > OOM_SCORE)
            && let Some(started) = self.started(process)
        {
            let of = format!("{proc}/{process}");
            steps.push(format!(
                "s=$(cat {of}/stat 2>/dev/null); set -- ${{s##*) }}; \
                 [ \"${{20}}\" = {started} ] && echo {OOM_SCORE} > {of}/oom_score_adj"
            ));
        }
        (!steps.is_empty()).then(|| steps.join("; "))
    }
}

/// Raises the limit and protects this process, where either is still to be done. For a thread that
/// may wait: it asks Homebrew Channel.
pub fn apply(tv: &dyn Tv, proc: &Proc) {
    let me = std::process::id();
    let before = proc.limits(me);
    let Some(command) = proc.command(me, before) else {
        logf!("root: nothing to change for the receive buffer and memory: {before:?}");
        return;
    };
    if run(tv, &command).is_none() {
        logf!("root: Homebrew Channel did not confirm the receive buffer and memory protection");
    }
    // Read back either way: a command without an answer may have run.
    logf!(
        "root: receive buffer and memory protection: {before:?} -> {:?}",
        proc.limits(me)
    );
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::homebrew::ShellTv;

    /// A `/proc` of files, which the command changes in a real shell.
    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str, limit: &str, score: &str) -> Self {
            let me = std::process::id();
            let dir = std::env::temp_dir().join(format!("nightjar-root-tune-{name}-{me}"));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("sys/net/core")).unwrap();
            fs::create_dir_all(dir.join(me.to_string())).unwrap();
            let fake = Self(dir);
            fake.write("sys/net/core/rmem_max", limit);
            fake.write(&format!("{me}/oom_score_adj"), score);
            // A name with a bracket and spaces in it, as any process may have.
            fake.write(&format!("{me}/stat"), &stat(me, "night) jar 7", 4711));
            fake
        }

        fn write(&self, file: &str, text: &str) {
            fs::write(self.0.join(file), format!("{text}\n")).unwrap();
        }

        fn limits(&self) -> (u64, i32) {
            let now = Proc(self.0.to_str().unwrap()).limits(std::process::id());
            (now.receive.unwrap(), now.oom_score.unwrap())
        }

        fn apply(&self) -> (u64, i32) {
            let tv = ShellTv {
                path: self.0.clone(),
            };
            apply(&tv, &Proc(self.0.to_str().unwrap()));
            self.limits()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn stat(process: u32, name: &str, started: u64) -> String {
        let between = "0 ".repeat(18);
        format!("{process} ({name}) S {between}{started} 0 0")
    }

    #[test]
    fn raises_the_limit_and_lowers_the_score() {
        let tv = Fake::new("both", "524288", "0");
        assert_eq!(tv.apply(), (RECEIVE_LIMIT, OOM_SCORE));
    }

    #[test]
    fn never_lowers_the_limit_nor_raises_the_score() {
        let tv = Fake::new("better", "16777216", "-1000");
        assert_eq!(tv.apply(), (16_777_216, -1000));
        // Only one of them is still to be done.
        let tv = Fake::new("half", "16777216", "100");
        assert_eq!(tv.apply(), (16_777_216, OOM_SCORE));
        let tv = Fake::new("other-half", "212992", "-1000");
        assert_eq!(tv.apply(), (RECEIVE_LIMIT, -1000));
    }

    #[test]
    fn a_limit_someone_raised_meanwhile_stays() {
        let tv = Fake::new("meanwhile", "524288", "-1000");
        let proc = Proc(tv.0.to_str().unwrap());
        let command = proc.command(std::process::id(), proc.limits(std::process::id()));
        tv.write("sys/net/core/rmem_max", "16777216");
        let shell = ShellTv { path: tv.0.clone() };
        run(&shell, &command.unwrap()).expect("it ran");
        assert_eq!(tv.limits(), (16_777_216, -1000));
    }

    #[test]
    fn another_process_of_the_same_number_keeps_its_score() {
        let tv = Fake::new("stranger", "16777216", "0");
        let me = std::process::id();
        let proc = Proc(tv.0.to_str().unwrap());
        let command = proc.command(me, proc.limits(me)).unwrap();
        // For root the number is a process that started at another time.
        tv.write(&format!("{me}/stat"), &stat(me, "umediaserver", 4712));
        let shell = ShellTv { path: tv.0.clone() };
        run(&shell, &command).expect("it ran");
        assert_eq!(tv.limits(), (16_777_216, 0));
        // Or there is none.
        fs::remove_file(tv.0.join(format!("{me}/stat"))).unwrap();
        run(&shell, &command).expect("it ran");
        assert_eq!(tv.limits(), (16_777_216, 0));
    }

    #[test]
    fn reads_when_this_very_process_started() {
        let started = PROC.started(std::process::id()).expect("a running process");
        assert!(started > 0);
        assert_eq!(PROC.started(std::process::id()), Some(started));
    }
}
