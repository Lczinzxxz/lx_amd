use super::plan::Life;

struct Free {
    words: Vec<u64>,
    room: usize,
}

impl Free {
    fn all(room: usize) -> Self {
        let mut words = vec![u64::MAX; room.div_ceil(64)];
        if let (Some(last), rest @ 1..) = (words.last_mut(), room % 64) {
            *last = (1 << rest) - 1;
        }
        Self { words, room }
    }

    fn from(&self, at: usize) -> Option<usize> {
        let mut word = at / 64;
        let mut bits = self.words.get(word)? & (u64::MAX << (at % 64));
        while bits == 0 {
            word += 1;
            bits = *self.words.get(word)?;
        }
        Some(word * 64 + bits.trailing_zeros() as usize)
    }

    fn take(&mut self, cursor: usize) -> Option<usize> {
        let page = self.from(cursor).or_else(|| self.from(0))?;
        self.words[page / 64] &= !(1 << (page % 64));
        Some(page)
    }

    fn put(&mut self, page: usize) {
        self.words[page / 64] |= 1 << (page % 64);
    }
}

pub(super) struct Chosen {
    pages: Vec<usize>,
    ends: Vec<usize>,
}

impl Chosen {
    pub fn of(&self, life: usize) -> &[usize] {
        let start = life.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.pages[start..self.ends[life]]
    }
}

pub(super) fn chosen(lives: &[Life], room: usize) -> Option<Chosen> {
    let ends: Vec<usize> = lives
        .iter()
        .scan(0, |end, life| {
            *end += life.pages;
            Some(*end)
        })
        .collect();
    let mut chosen = Chosen { pages: vec![0; ends.last().copied().unwrap_or(0)], ends };
    let mut by_first: Vec<usize> = (0..lives.len()).collect();
    let mut by_last = by_first.clone();
    by_first.sort_by_key(|&i| lives[i].first);
    by_last.sort_by_key(|&i| lives[i].last);
    let mut over = by_last.into_iter().peekable();
    let mut free = Free::all(room);
    let mut cursor = 0;
    for i in by_first {
        while let Some(done) = over.next_if(|&done| lives[done].last < lives[i].first) {
            chosen.of(done).iter().for_each(|&page| free.put(page));
        }
        let end = chosen.ends[i];
        for slot in &mut chosen.pages[end - lives[i].pages..end] {
            *slot = free.take(cursor)?;
            cursor = (*slot + 1) % free.room;
        }
    }
    Some(chosen)
}

#[derive(Default)]
pub(super) struct Sharers {
    starts: Vec<usize>,
    users: Vec<u32>,
    seen: Vec<u64>,
}

impl Sharers {
    pub fn index(&mut self, lists: &[&[usize]]) {
        let pages = lists.iter().flat_map(|list| list.iter()).max().map_or(0, |&last| last + 1);
        self.starts.clear();
        self.starts.resize(pages + 1, 0);
        for &page in lists.iter().flat_map(|list| list.iter()) {
            self.starts[page + 1] += 1;
        }
        for page in 0..pages {
            self.starts[page + 1] += self.starts[page];
        }
        let mut next = self.starts.clone();
        self.users.clear();
        self.users.resize(self.starts[pages], 0);
        for (i, list) in lists.iter().enumerate() {
            for &page in *list {
                self.users[next[page]] = i as u32;
                next[page] += 1;
            }
        }
        self.seen.clear();
        self.seen.resize(lists.len().div_ceil(64), 0);
    }

    pub fn after(&mut self, i: usize, list: &[usize], mut each: impl FnMut(usize)) {
        for &page in list {
            let users = &self.users[self.starts[page]..self.starts[page + 1]];
            for &user in users.iter().rev().take_while(|&&user| user as usize > i) {
                self.seen[user as usize / 64] |= 1 << (user % 64);
            }
        }
        for (word, bits) in self.seen.iter_mut().enumerate().skip(i / 64) {
            while *bits != 0 {
                each(word * 64 + bits.trailing_zeros() as usize);
                *bits &= *bits - 1;
            }
        }
    }
}
