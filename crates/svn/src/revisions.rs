use crate::{Result, RevisionRange, Snapshot, Svn, WorkingCopy};

impl Svn {
    /// Desktop scan only. Write guards keep using status() without a second walk.
    /// A failed optional read must never turn a confirmed commit into a failure.
    pub fn status_with_revisions(
        &self,
        wc: &WorkingCopy,
    ) -> Result<(Snapshot, Option<RevisionRange>)> {
        std::thread::scope(|scope| {
            let reader = std::thread::Builder::new()
                .spawn_scoped(scope, || parse(&self.revision_bytes(&wc.root).ok()?));
            let snapshot = self.status(wc)?;
            let revisions = reader
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .filter(|_| !snapshot.wc_locked && !snapshot.incomplete);
            self.check_cancel()?;
            Ok((snapshot, revisions))
        })
    }
}

// svnversion -n prints MIN[:MAX]M?S?P?. The status snapshot is the source of
// truth for changes, including unversioned files that M does not count.
fn parse(bytes: &[u8]) -> Option<RevisionRange> {
    let raw = std::str::from_utf8(bytes).ok()?;
    let sparse = raw.ends_with('P');
    let raw = raw.strip_suffix('P').unwrap_or(raw);
    let switched = raw.ends_with('S');
    let raw = raw.strip_suffix('S').unwrap_or(raw);
    let raw = raw.strip_suffix('M').unwrap_or(raw);
    let (first, last) = raw.split_once(':').unwrap_or((raw, raw));
    let number = |s: &str| {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let (low, high) = (number(first)?, number(last)?);
    (low <= high).then_some(RevisionRange {
        low,
        high,
        switched,
        sparse,
    })
}

#[test]
fn parses_only_svnversion_revision_output() {
    for (raw, low, high, switched, sparse) in [
        ("0", 0, 0, false, false),
        ("9M", 9, 9, false, false),
        ("11:20", 11, 20, false, false),
        ("12:19MSP", 12, 19, true, true),
        ("20P", 20, 20, false, true),
        ("20S", 20, 20, true, false),
    ] {
        assert_eq!(
            parse(raw.as_bytes()),
            Some(RevisionRange {
                low,
                high,
                switched,
                sparse
            })
        );
    }
    for raw in [
        "",
        "Unversioned directory",
        "1:",
        "4:3",
        "2:3:4",
        "1\n2",
        "+3",
        "7MM",
        "2PS",
        "1X",
        "18446744073709551616",
    ] {
        assert_eq!(parse(raw.as_bytes()), None);
    }
}
