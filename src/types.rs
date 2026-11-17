use std::cell::RefCell;

#[derive(Debug)]
pub struct StringPool {
    chunks: RefCell<Vec<String>>,
    spills: RefCell<Vec<String>>,
    chunk_size: usize,
}

impl StringPool {
    pub fn new(chunk_size: usize) -> Self {
        let c = vec![String::with_capacity(chunk_size)];
        Self {
            chunks: RefCell::new(c),
            spills: Vec::new().into(),
            chunk_size,
        }
    }

    pub fn get_chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// Takes a string, finds/creates a pool with space,
    /// appends it, and returns a stable reference.
    pub fn push(&self, s: &str) -> &str {
        let s_len = s.len();

        if s_len >= self.chunk_size {
            let mut spills = self.spills.borrow_mut();
            spills.push(s.to_string());
            let last = spills.last().unwrap();
            return unsafe { &*(last.as_str() as *const str) };
        }

        let mut chunks = self.chunks.borrow_mut();

        let active_chunk = {
            let last_chunk = chunks.last().unwrap();
            if (last_chunk.capacity() - last_chunk.len()) < s_len {
                chunks.push(String::with_capacity(self.chunk_size));
            }
            chunks.last_mut().unwrap()
        };

        let start = active_chunk.len();
        active_chunk.push_str(s);

        // SAFETY: We never shrink or reallocate the individual Strings in the Vec.
        // Even if the Vec itself reallocates its pointer array, the Strings point
        // to separate heap allocations that remain stationary.
        unsafe {
            let ptr = active_chunk.as_ptr().add(start);
            let slice = std::slice::from_raw_parts(ptr, s_len);
            std::str::from_utf8_unchecked(slice)
        }
    }

    pub fn add_spill(&self, spill: String) -> &str {
        let mut spills = self.spills.borrow_mut();
        spills.push(spill);
        let last = spills.last().unwrap();

        unsafe { &*(last.as_str() as *const str) }
    }

    /// Flatten the pool into the contiguous byte layout used by the binary
    /// format (chunks first, then spills).
    pub fn as_bytes(&self) -> Vec<u8> {
        let chunks = self.chunks.borrow();
        let spills = self.spills.borrow();

        let total = chunks.iter().map(|chunk| chunk.len()).sum::<usize>()
            + spills.iter().map(|spill| spill.len()).sum::<usize>();

        let mut out = Vec::with_capacity(total);
        for chunk in chunks.iter() {
            out.extend_from_slice(chunk.as_bytes());
        }
        for spill in spills.iter() {
            out.extend_from_slice(spill.as_bytes());
        }

        out
    }
}
