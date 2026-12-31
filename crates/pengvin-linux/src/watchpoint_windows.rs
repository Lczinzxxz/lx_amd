//! Windows hardware debug-register watchpoint API matching `watchpoint.rs`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read = 1,
    Write = 2,
    ReadWrite = 3,
    Execute = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum Width {
    One = 1,
    Two = 2,
    Four = 4,
    Eight = 8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Regs {
    pub rax: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rbx: u64,
    pub rsp: u64,
    pub rbp: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub rflags: u64,
    pub xmm: [[u8; 16]; 16],
    pub has_xmm: bool,
}

impl Regs {
    pub fn gpr(&self, idx: u8) -> u64 {
        match idx & 15 {
            0 => self.rax,
            1 => self.rcx,
            2 => self.rdx,
            3 => self.rbx,
            4 => self.rsp,
            5 => self.rbp,
            6 => self.rsi,
            7 => self.rdi,
            8 => self.r8,
            9 => self.r9,
            10 => self.r10,
            11 => self.r11,
            12 => self.r12,
            13 => self.r13,
            14 => self.r14,
            _ => self.r15,
        }
    }

    pub fn gpr_name(idx: u8, bytes: u8) -> &'static str {
        const N64: [&str; 16] = [
            "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11",
            "r12", "r13", "r14", "r15",
        ];
        const N32: [&str; 16] = [
            "eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "r8d", "r9d", "r10d", "r11d",
            "r12d", "r13d", "r14d", "r15d",
        ];
        const N16: [&str; 16] = [
            "ax", "cx", "dx", "bx", "sp", "bp", "si", "di", "r8w", "r9w", "r10w", "r11w", "r12w",
            "r13w", "r14w", "r15w",
        ];
        const N8: [&str; 16] = [
            "al", "cl", "dl", "bl", "spl", "bpl", "sil", "dil", "r8b", "r9b", "r10b", "r11b",
            "r12b", "r13b", "r14b", "r15b",
        ];
        let i = (idx & 15) as usize;
        match bytes {
            1 => N8[i],
            2 => N16[i],
            4 => N32[i],
            _ => N64[i],
        }
    }

    pub fn xmm_name(idx: u8) -> &'static str {
        const XMM: [&str; 16] = [
            "xmm0", "xmm1", "xmm2", "xmm3", "xmm4", "xmm5", "xmm6", "xmm7", "xmm8", "xmm9",
            "xmm10", "xmm11", "xmm12", "xmm13", "xmm14", "xmm15",
        ];
        XMM[(idx & 15) as usize]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub address: u64,
    pub kind: Kind,
    pub width: Width,
    pub tid: i32,
    pub regs: Regs,
    pub prev_bytes: [u8; 16],
    pub prev_len: u8,
    pub watched_value: Option<u64>,
}

pub type OnHit = fn(&Hit);

pub struct WatchGuard;

impl WatchGuard {
    pub fn armed_threads(&self) -> usize {
        0
    }

    pub fn failed_threads(&self) -> usize {
        0
    }

    pub fn leak(self) {
        std::mem::forget(self);
    }
}

impl Drop for WatchGuard {
    fn drop(&mut self) {}
}

pub fn watch_process(
    _address: u64,
    _kind: Kind,
    _width: Width,
    _on_hit: OnHit,
) -> Result<WatchGuard, String> {
    Err("hardware watchpoints are not yet implemented on Windows".into())
}
