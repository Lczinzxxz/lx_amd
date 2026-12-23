//! LARP DXGI segment split — sample each memory group independently.
//!
//! Keeps a failed query on one group from poisoning the other. Pure Rust
//! combinator; the caller passes a closure that performs the real
//! IDXGIAdapter4::QueryVideoMemoryInfo (or D3DKMT equivalent) call.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SegmentPair<T> {
    pub local: Option<T>,
    pub non_local: Option<T>,
}

impl<T> SegmentPair<T> {
    /// Call `query(0)` for the local segment and `query(1)` for the non-local one.
    pub fn sample<F: FnMut(u32) -> Option<T>>(mut query: F) -> Self {
        Self { local: query(0), non_local: query(1) }
    }

    pub fn into_array(self) -> [Option<T>; 2] { [self.local, self.non_local] }

    pub fn either(&self) -> Option<&T> { self.local.as_ref().or(self.non_local.as_ref()) }

    pub fn any(&self) -> bool { self.local.is_some() || self.non_local.is_some() }

    pub fn map<U, F: FnMut(T) -> U>(self, mut f: F) -> SegmentPair<U> {
        SegmentPair { local: self.local.map(&mut f), non_local: self.non_local.map(&mut f) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_side_failing_does_not_poison_the_other() {
        let pair = SegmentPair::sample(|g| if g == 0 { Some(42u32) } else { None });
        assert_eq!(pair.local, Some(42));
        assert_eq!(pair.non_local, None);
        assert!(pair.any());
        assert_eq!(pair.either(), Some(&42));
    }

    #[test]
    fn both_fail_returns_none_pair() {
        let pair: SegmentPair<u32> = SegmentPair::sample(|_| None);
        assert!(!pair.any());
        assert_eq!(pair.either(), None);
    }
}
