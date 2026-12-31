//! The decision behind live code patching, apart from the Win32 calls that gather its inputs, so it
//! is tested on the host: bytes of the running game are changed only when every other thread of the
//! process is accounted for and none of them is executing inside the bytes.

/// What was learned about the process's other threads.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ThreadSurvey {
    /// The thread list is complete: the snapshot worked and every thread could be opened.
    pub listed: bool,
    /// Threads that could not be suspended.
    pub suspend_failed: usize,
    /// Suspended threads whose position could not be read.
    pub context_failed: usize,
    /// Instruction pointer of every suspended thread that could be read.
    pub rips: Vec<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    Write,
    /// Let the threads go and try again; the text says why.
    Retry(&'static str),
}

/// `spans` are the byte ranges `(start, length)` about to be rewritten. A thread whose instruction
/// pointer is strictly inside a span (not at its first byte) would resume in the middle of new code.
pub fn gate(survey: &ThreadSurvey, spans: &[(usize, usize)]) -> Gate {
    if !survey.listed {
        return Gate::Retry("a thread of the process could not be listed or opened");
    }
    if survey.suspend_failed > 0 {
        return Gate::Retry("a thread of the process could not be suspended");
    }
    if survey.context_failed > 0 {
        return Gate::Retry("a suspended thread's position could not be read");
    }
    let inside = survey
        .rips
        .iter()
        .any(|&rip| spans.iter().any(|&(at, len)| rip as usize > at && (rip as usize) < at + len));
    if inside {
        return Gate::Retry("a game thread stood inside the code to be changed");
    }
    Gate::Write
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(rips: &[u64]) -> ThreadSurvey {
        ThreadSurvey { listed: true, suspend_failed: 0, context_failed: 0, rips: rips.to_vec() }
    }

    #[test]
    fn writes_only_when_everything_is_accounted_for() {
        assert_eq!(gate(&ok(&[]), &[(0x1000, 5)]), Gate::Write);
        assert_eq!(gate(&ok(&[0x2000, 0x0fff, 0x1005]), &[(0x1000, 5)]), Gate::Write);
    }

    #[test]
    fn a_thread_inside_the_bytes_blocks_the_write() {
        for rip in [0x1001u64, 0x1004] {
            assert!(matches!(gate(&ok(&[rip]), &[(0x1000, 5)]), Gate::Retry(_)), "{rip:#x}");
        }
        // At the first byte the thread has executed none of the old bytes yet: allowed.
        assert_eq!(gate(&ok(&[0x1000]), &[(0x1000, 5)]), Gate::Write);
        // Any span counts.
        assert!(matches!(gate(&ok(&[0x3002]), &[(0x1000, 5), (0x3000, 5)]), Gate::Retry(_)));
    }

    #[test]
    fn any_unknown_thread_fails_closed() {
        let mut s = ok(&[]);
        s.listed = false;
        assert!(matches!(gate(&s, &[(0x1000, 5)]), Gate::Retry(_)));
        let mut s = ok(&[]);
        s.suspend_failed = 1;
        assert!(matches!(gate(&s, &[(0x1000, 5)]), Gate::Retry(_)));
        let mut s = ok(&[]);
        s.context_failed = 1;
        assert!(matches!(gate(&s, &[(0x1000, 5)]), Gate::Retry(_)));
        // The default survey (nothing learned) never allows a write.
        assert!(matches!(gate(&ThreadSurvey::default(), &[]), Gate::Retry(_)));
    }
}
